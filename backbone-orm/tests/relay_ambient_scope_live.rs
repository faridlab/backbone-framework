//! Live proof that `relay_ambient_scope` carries the request's org scope onto a transaction the
//! caller opened itself, and does nothing when no scope is in force.
//!
//! Gated on `BACKBONE_ORM_RLS_DSN` (a DSN for any reachable database, e.g.
//! `postgresql://postgres:postgres@localhost:5433/postgres`). When it is unset the tests skip, so
//! a checkout without a database still passes.

use backbone_orm::org_scope::{relay_ambient_scope, with_org_request_scope, OrgScope};
use sqlx::postgres::PgPoolOptions;
use sqlx::{PgPool, Row};
use uuid::Uuid;

fn dsn() -> Option<String> {
    std::env::var("BACKBONE_ORM_RLS_DSN").ok()
}

async fn pool(dsn: &str) -> PgPool {
    PgPoolOptions::new()
        .max_connections(3)
        .connect(dsn)
        .await
        .expect("connect")
}

/// Open a fresh transaction, relay the ambient scope onto it, and read the acting unit back.
async fn acting_unit_on_own_transaction(pool: &PgPool) -> String {
    let mut tx = pool.begin().await.expect("begin");
    relay_ambient_scope(&mut tx).await.expect("relay");
    let row = sqlx::query("SELECT current_setting('app.acting_unit_id', true) AS unit")
        .fetch_one(&mut *tx)
        .await
        .expect("read back");
    tx.rollback().await.expect("rollback");
    row.get::<Option<String>, _>("unit").unwrap_or_default()
}

#[tokio::test]
async fn the_ambient_scope_reaches_a_transaction_the_caller_opened() {
    let Some(dsn) = dsn() else {
        eprintln!("skipping: BACKBONE_ORM_RLS_DSN not set");
        return;
    };
    let pool = pool(&dsn).await;
    let unit = Uuid::new_v4();

    let seen = with_org_request_scope(&pool, OrgScope::for_company_unit(unit), async {
        acting_unit_on_own_transaction(&pool).await
    })
    .await
    .expect("scope");

    assert_eq!(seen, unit.to_string());
}

#[tokio::test]
async fn without_a_scope_nothing_is_bound() {
    let Some(dsn) = dsn() else {
        eprintln!("skipping: BACKBONE_ORM_RLS_DSN not set");
        return;
    };
    let pool = pool(&dsn).await;

    assert_eq!(acting_unit_on_own_transaction(&pool).await, "");
}
