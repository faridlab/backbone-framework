//! Live proof of the typed tenancy handles in `backbone_orm::scoped_conn`.
//!
//! Gated on `BACKBONE_ORM_RLS_DSN` (a superuser DSN, e.g.
//! `postgresql://postgres:postgres@127.0.0.1:5432/postgres`). When it is unset the tests skip, so
//! a checkout without a database still passes.
//!
//! The compile-time half of the contract (a `ScopedPool` is not an executor, a verb taking
//! `&ScopedConn` cannot be handed a pool, a scoped connection cannot be forged or spawned away)
//! lives in the module's `compile_fail` doctests. These tests prove the runtime half against a
//! real row level security fence: each one replays a hazard that once reached the dev stack.

use backbone_orm::company_scope::with_request_scope;
use backbone_orm::org_scope::{fetch_optional_row_scoped, with_org_request_scope, OrgScope};
use backbone_orm::scoped_conn::{enter_org_scope, join_scope, ScopeError, ScopedConn, ScopedPool};
use backbone_orm::write_tx::in_write_tx;
use sqlx::postgres::PgPoolOptions;
use sqlx::{PgPool, Row};
use std::time::Duration;
use uuid::Uuid;

fn admin_dsn() -> Option<String> {
    std::env::var("BACKBONE_ORM_RLS_DSN").ok()
}

async fn pool_for(dsn: &str, max: u32) -> PgPool {
    PgPoolOptions::new()
        .max_connections(max)
        .acquire_timeout(Duration::from_secs(3))
        .connect(dsn)
        .await
        .expect("connect")
}

/// A fenced table in a schema of its own, an application role that row level security applies
/// to, and one row on `unit`. Returns the schema name and a pool logged in as the role.
struct Fence {
    schema: String,
    role: String,
    admin: PgPool,
    app: PgPool,
}

impl Fence {
    async fn new(dsn: &str, unit: Uuid, app_connections: u32) -> Self {
        let suffix = &Uuid::new_v4().simple().to_string()[..8];
        let schema = format!("scoped_conn_{suffix}");
        let role = format!("scoped_conn_app_{suffix}");
        let admin = pool_for(dsn, 2).await;
        sqlx::raw_sql(&format!(
            "CREATE SCHEMA {schema}; \
             CREATE TABLE {schema}.t (id uuid PRIMARY KEY, \
                 org_unit_id uuid NOT NULL \
                     DEFAULT nullif(current_setting('app.acting_unit_id', true), '')::uuid, \
                 state text NOT NULL); \
             ALTER TABLE {schema}.t ENABLE ROW LEVEL SECURITY; \
             ALTER TABLE {schema}.t FORCE ROW LEVEL SECURITY; \
             CREATE POLICY t_org ON {schema}.t FOR ALL \
                 USING (org_unit_id = ANY(string_to_array(current_setting('app.scope_unit_ids', true), ',')::uuid[])) \
                 WITH CHECK (org_unit_id = ANY(string_to_array(current_setting('app.scope_unit_ids', true), ',')::uuid[])); \
             CREATE ROLE {role} LOGIN PASSWORD 'scopedpw'; \
             GRANT USAGE ON SCHEMA {schema} TO {role}; \
             GRANT SELECT, INSERT, UPDATE ON {schema}.t TO {role};"
        ))
        .execute(&admin)
        .await
        .expect("fence setup");
        sqlx::query(&format!(
            "INSERT INTO {schema}.t (id, org_unit_id, state) VALUES ($1, $2, 'active')"
        ))
        .bind(Uuid::new_v4())
        .bind(unit)
        .execute(&admin)
        .await
        .expect("seed");
        let after_at = dsn.rsplit('@').next().expect("dsn has a host part");
        let app = pool_for(
            &format!("postgresql://{role}:scopedpw@{after_at}"),
            app_connections,
        )
        .await;
        Self {
            schema,
            role,
            admin,
            app,
        }
    }

    fn pause_all(&self) -> String {
        format!("UPDATE {}.t SET state = 'paused'", self.schema)
    }

    async fn drop(self) {
        self.app.close().await;
        sqlx::raw_sql(&format!(
            "DROP SCHEMA {} CASCADE; DROP ROLE {};",
            self.schema, self.role
        ))
        .execute(&self.admin)
        .await
        .expect("teardown");
        self.admin.close().await;
    }
}

async fn acting_unit_on(conn: &ScopedConn) -> String {
    conn.fetch_one(sqlx::query(
        "SELECT coalesce(current_setting('app.acting_unit_id', true), '') AS unit",
    ))
    .await
    .expect("read acting unit")
    .get("unit")
}

/// The digest write service shape: a module verb that wrote on the bare pool affected no row
/// under the composer's scope, so the verb answered "not found". The same verb on a `ScopedPool`
/// rides the scope and finds the row, with no change at the composer.
#[tokio::test]
async fn a_scoped_pool_write_rides_the_scope_where_a_bare_pool_write_sees_nothing() {
    let Some(dsn) = admin_dsn() else {
        eprintln!("skipping: BACKBONE_ORM_RLS_DSN not set");
        return;
    };
    let unit = Uuid::new_v4();
    let fence = Fence::new(&dsn, unit, 2).await;
    let module_pool = ScopedPool::new(fence.app.clone());

    let (bare, typed) =
        with_org_request_scope(&fence.app, OrgScope::for_company_unit(unit), async {
            let bare = sqlx::query(&fence.pause_all())
                .execute(module_pool.unfenced_pool())
                .await
                .expect("bare write")
                .rows_affected();
            let typed = module_pool
                .execute(sqlx::query(&fence.pause_all()))
                .await
                .expect("scoped write")
                .rows_affected();
            (bare, typed)
        })
        .await
        .expect("scope");

    assert_eq!(
        bare, 0,
        "a bare-pool write carries no fence and sees no row"
    );
    assert_eq!(
        typed, 1,
        "the scoped pool rides the composer's scope and finds the row"
    );

    // Unscoped, the module still runs (its own tests need no scope); the fence fails closed.
    let unscoped = module_pool
        .execute(sqlx::query(&fence.pause_all()))
        .await
        .expect("unscoped write")
        .rows_affected();
    assert_eq!(unscoped, 0);
    let lease = module_pool.acquire().await.expect("lease");
    assert!(
        !lease.is_scoped(),
        "no scope bound: the lease is a plain pool connection"
    );
    drop(lease);

    fence.drop().await;
}

/// A legacy company scope nested inside an org scope makes its own connection the task's
/// current request connection, and that connection carries no org variables. The untyped helper
/// follows it and reads no acting unit; the scoped connection stays on the connection its scope
/// bound.
#[tokio::test]
async fn a_scoped_conn_is_not_shadowed_by_a_nested_scope_of_another_kind() {
    let Some(dsn) = admin_dsn() else {
        eprintln!("skipping: BACKBONE_ORM_RLS_DSN not set");
        return;
    };
    let pool = pool_for(&dsn, 2).await;
    let unit = Uuid::new_v4();

    let (untyped, typed) = enter_org_scope(
        &pool,
        OrgScope::for_company_unit(unit),
        async |conn: &ScopedConn| {
            with_request_scope(&pool, Uuid::new_v4(), async {
                let untyped: String = fetch_optional_row_scoped(
                    &pool,
                    sqlx::query(
                        "SELECT coalesce(current_setting('app.acting_unit_id', true), '') AS unit",
                    ),
                )
                .await
                .expect("untyped read")
                .expect("one row")
                .get("unit");
                (untyped, acting_unit_on(conn).await)
            })
            .await
            .expect("legacy scope")
        },
    )
    .await
    .expect("org scope");

    assert_eq!(
        untyped, "",
        "the untyped helper follows the shadowing connection"
    );
    assert_eq!(
        typed,
        unit.to_string(),
        "the scoped connection keeps its own scope"
    );
}

/// Entering the scope already in force joins it: on a one-connection pool a second connection
/// could never be had, so success proves no second one was taken.
#[tokio::test]
async fn entering_the_ambient_scope_again_joins_it() {
    let Some(dsn) = admin_dsn() else {
        eprintln!("skipping: BACKBONE_ORM_RLS_DSN not set");
        return;
    };
    let pool = pool_for(&dsn, 1).await;
    let scope = OrgScope::for_company_unit(Uuid::new_v4());

    let inner = enter_org_scope(&pool, scope.clone(), async |_outer: &ScopedConn| {
        // A helper that enters for itself, as self-scoping helpers do, from both entry points.
        let typed = enter_org_scope(&pool, scope.clone(), async |conn: &ScopedConn| {
            acting_unit_on(conn).await
        })
        .await
        .expect("typed re-entry joins");
        let untyped = with_org_request_scope(&pool, scope.clone(), async { "joined" })
            .await
            .expect("untyped re-entry joins");
        (typed, untyped)
    })
    .await
    .expect("outer");

    assert_eq!(inner.0, scope.acting_unit_id().to_string());
    assert_eq!(inner.1, "joined");
}

/// Entering a different scope while one is bound is refused, and the body never runs.
#[tokio::test]
async fn entering_a_different_scope_inside_one_is_refused() {
    let Some(dsn) = admin_dsn() else {
        eprintln!("skipping: BACKBONE_ORM_RLS_DSN not set");
        return;
    };
    let pool = pool_for(&dsn, 2).await;

    let refused =
        with_org_request_scope(&pool, OrgScope::for_company_unit(Uuid::new_v4()), async {
            enter_org_scope(
                &pool,
                OrgScope::for_company_unit(Uuid::new_v4()),
                async |_: &ScopedConn| panic!("the body of a refused entry must not run"),
            )
            .await
        })
        .await
        .expect("outer");

    assert!(
        matches!(refused, Err(ScopeError::NestedScope)),
        "got {refused:?}"
    );
}

/// Below the composition edge, code joins whatever scope the edge entered; with none, it is told
/// so instead of running unfenced.
#[tokio::test]
async fn join_scope_needs_a_bound_scope() {
    let Some(dsn) = admin_dsn() else {
        eprintln!("skipping: BACKBONE_ORM_RLS_DSN not set");
        return;
    };
    let pool = pool_for(&dsn, 1).await;
    let unit = Uuid::new_v4();

    let outside = join_scope(async |_: &ScopedConn| ()).await;
    assert!(
        matches!(outside, Err(ScopeError::NotInScope)),
        "got {outside:?}"
    );

    let inside = with_org_request_scope(&pool, OrgScope::for_company_unit(unit), async {
        join_scope(async |conn: &ScopedConn| acting_unit_on(conn).await).await
    })
    .await
    .expect("scope")
    .expect("joined");
    assert_eq!(inside, unit.to_string());
}

/// With a database per tenant, a module pool must never borrow the scope another pool opened.
#[tokio::test]
async fn a_scoped_pool_refuses_another_databases_scope() {
    let Some(dsn) = admin_dsn() else {
        eprintln!("skipping: BACKBONE_ORM_RLS_DSN not set");
        return;
    };
    let tenant_a = pool_for(&dsn, 1).await;
    let tenant_b = ScopedPool::new(pool_for(&dsn, 1).await);

    let (scoped, leased) = with_org_request_scope(
        &tenant_a,
        OrgScope::for_company_unit(Uuid::new_v4()),
        async {
            let scoped = tenant_b.scoped(async |_: &ScopedConn| ()).await;
            let leased = tenant_b.acquire().await.map(|_| ());
            (scoped, leased)
        },
    )
    .await
    .expect("scope");

    assert!(
        matches!(scoped, Err(ScopeError::OtherDatabase)),
        "got {scoped:?}"
    );
    assert!(
        matches!(leased, Err(ScopeError::OtherDatabase)),
        "got {leased:?}"
    );
}

/// A write transaction opened inside the scope begins on the scoped connection, so a statement
/// through the handle is part of it and rolls back with it.
#[tokio::test]
async fn a_scoped_conn_statement_joins_the_write_transaction() {
    let Some(dsn) = admin_dsn() else {
        eprintln!("skipping: BACKBONE_ORM_RLS_DSN not set");
        return;
    };
    let unit = Uuid::new_v4();
    let fence = Fence::new(&dsn, unit, 1).await;
    let pause = fence.pause_all();

    let outcome = enter_org_scope(
        &fence.app,
        OrgScope::for_company_unit(unit),
        async |conn: &ScopedConn| {
            let failed: Result<(), sqlx::Error> = in_write_tx(&fence.app, async {
                conn.execute(sqlx::query(&pause)).await?;
                Err(sqlx::Error::RowNotFound)
            })
            .await;
            let state: String = conn
                .fetch_one(sqlx::query(&format!(
                    "SELECT state FROM {}.t",
                    fence.schema
                )))
                .await
                .expect("read back")
                .get("state");
            (failed.is_err(), state)
        },
    )
    .await
    .expect("scope");

    assert!(outcome.0, "the transaction body failed");
    assert_eq!(
        outcome.1, "active",
        "the scoped write rolled back with the transaction"
    );
    fence.drop().await;
}

/// A four-level typed nest fits in a 1 MB thread: joining adds no scope frame.
#[test]
fn a_deep_typed_nest_fits_in_a_small_stack() {
    let Some(dsn) = admin_dsn() else {
        eprintln!("skipping: BACKBONE_ORM_RLS_DSN not set");
        return;
    };
    let worker = std::thread::Builder::new()
        .stack_size(1 << 20)
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("runtime");
            rt.block_on(async {
                let pool = pool_for(&dsn, 1).await;
                let s = OrgScope::for_company_unit(Uuid::new_v4());
                enter_org_scope(&pool, s.clone(), async |_: &ScopedConn| {
                    enter_org_scope(&pool, s.clone(), async |_: &ScopedConn| {
                        enter_org_scope(&pool, s.clone(), async |_: &ScopedConn| {
                            enter_org_scope(&pool, s.clone(), async |_: &ScopedConn| 4).await
                        })
                        .await
                    })
                    .await
                })
                .await
                .expect("level 1")
                .expect("level 2")
                .expect("level 3")
                .expect("level 4")
            })
        })
        .expect("spawn");
    assert_eq!(
        worker
            .join()
            .expect("the nest must not overflow a 1 MB stack"),
        4
    );
}
