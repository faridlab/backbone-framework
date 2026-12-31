//! Live proof that a write cut off at any moment is undone whole and leaves nothing on its connection.
//!
//! A server drops a request's future when its client hangs up, and a timeout drops the work it wraps.
//! Each case runs one write again and again and cuts it one wait later every time, until it runs to its
//! end, so every wait is a cut once.
//!
//! Gated on `BACKBONE_ORM_RLS_DSN`, like the other live tests of this crate.

use std::future::{poll_fn, Future};
use std::task::Poll;
use std::time::Duration;

use backbone_orm::org_scope::{execute_scoped, with_org_request_scope, OrgScope};
use backbone_orm::release_check::close_unclean;
use backbone_orm::write_tx::in_write_tx;
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use uuid::Uuid;

/// More waits than any write here has; reaching it means a write never ended.
const MOST_WAITS: usize = 100;
/// Cuts leave the database's answer unread or, after this wait, read by nobody.
const LATE: [Duration; 2] = [Duration::ZERO, Duration::from_millis(3)];

/// Runs `work` until it has waited `waits` times, lets the database answer for `late`, and drops it.
/// `None` when it was cut.
async fn cut_after<F: Future>(waits: usize, late: Duration, work: F) -> Option<F::Output> {
    let mut work = Box::pin(work);
    let mut waited = 0;
    let ended = poll_fn(|cx| match work.as_mut().poll(cx) {
        Poll::Ready(output) => Poll::Ready(Some(output)),
        Poll::Pending if waited == waits => Poll::Ready(None),
        Poll::Pending => {
            waited += 1;
            Poll::Pending
        }
    })
    .await;
    if ended.is_none() && !late.is_zero() {
        tokio::time::sleep(late).await;
    }
    ended
}

/// The database of a case and the table it writes to.
struct Case {
    dsn: String,
    admin: PgPool,
    table: &'static str,
}

impl Case {
    async fn new(table: &'static str) -> Option<Self> {
        let Ok(dsn) = std::env::var("BACKBONE_ORM_RLS_DSN") else {
            eprintln!("skipping: BACKBONE_ORM_RLS_DSN not set");
            return None;
        };
        let admin = PgPool::connect(&dsn).await.unwrap();
        sqlx::raw_sql(&format!(
            "DROP TABLE IF EXISTS {table}; CREATE TABLE {table} (id uuid PRIMARY KEY)"
        ))
        .execute(&admin)
        .await
        .unwrap();
        Some(Self { dsn, admin, table })
    }

    /// One connection, so that whoever comes next gets the one the cut write used.
    async fn pool(&self, options: PgPoolOptions) -> PgPool {
        let options = options.max_connections(1);
        options.connect(&self.dsn).await.unwrap()
    }

    fn insert(&self) -> &'static str {
        Box::leak(format!("INSERT INTO {} VALUES ($1)", self.table).into_boxed_str())
    }

    async fn saved(&self, id: Uuid) -> bool {
        sqlx::query_scalar(&format!(
            "SELECT EXISTS (SELECT 1 FROM {} WHERE id = $1)",
            self.table
        ))
        .bind(id)
        .fetch_one(&self.admin)
        .await
        .unwrap()
    }

    /// What the next user of the pool's connection finds wrong.
    async fn left_on(&self, pool: &PgPool) -> Vec<&'static str> {
        let mut found = Vec::new();
        let scope: String = sqlx::query_scalar(
            "SELECT concat(current_setting('app.company_id', true), \
                           current_setting('app.scope_unit_ids', true), \
                           current_setting('app.acting_unit_id', true))",
        )
        .fetch_one(pool)
        .await
        .unwrap();
        if !scope.is_empty() {
            found.push("the scope of another request");
        }
        let id = Uuid::new_v4();
        sqlx::query(self.insert())
            .bind(id)
            .execute(pool)
            .await
            .unwrap();
        if !self.saved(id).await {
            found.push("the next write answered Ok and was not saved");
        }
        found
    }

    async fn drop_table(self) {
        let drop = format!("DROP TABLE {}", self.table);
        sqlx::raw_sql(&drop).execute(&self.admin).await.unwrap();
    }
}

async fn insert(pool: &PgPool, sql: &'static str, id: Uuid) -> Result<(), sqlx::Error> {
    execute_scoped(pool, sqlx::query(sql).bind(id)).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_request_cut_inside_its_write_does_not_lend_its_scope_to_the_next() {
    let Some(case) = Case::new("public.cut_off_request").await else {
        return;
    };
    let sql = case.insert();
    let mut found = Vec::new();
    for late in LATE {
        for waits in 0..MOST_WAITS {
            let pool = case.pool(PgPoolOptions::new()).await;
            let own = pool.clone();
            // In a task, as a request is: what a drop spawns then runs in the server's order.
            let ended = tokio::spawn(cut_after(waits, late, async move {
                let scope = OrgScope::for_company_unit(Uuid::new_v4());
                let write = in_write_tx(&own, insert(&own, sql, Uuid::new_v4()));
                with_org_request_scope(&own, scope, write).await?
            }))
            .await
            .unwrap();
            for left in case.left_on(&pool).await {
                found.push(format!("cut at wait {waits}, {late:?} late: {left}"));
            }
            if let Some(answer) = ended {
                answer.unwrap();
                break;
            }
            assert!(waits + 1 < MOST_WAITS, "the write never ended");
        }
    }
    case.drop_table().await;
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_write_whose_nested_write_was_cut_is_saved_whole_or_refused_whole() {
    let Some(case) = Case::new("public.cut_off_nested").await else {
        return;
    };
    let sql = case.insert();
    let (mut found, mut kept, mut refused) = (Vec::new(), 0, 0);
    // What the outer write does after the cut: more work or none.
    for more in [false, true] {
        for late in LATE {
            for waits in 0..MOST_WAITS {
                let pool = case.pool(PgPoolOptions::new()).await;
                let own = pool.clone();
                let [before, nested, after] = [(); 3].map(|()| Uuid::new_v4());
                let (answer, cut) = tokio::spawn(async move {
                    let mut cut = false;
                    let answer = in_write_tx(&own, async {
                        insert(&own, sql, before).await?;
                        let inner = in_write_tx(&own, insert(&own, sql, nested));
                        cut = cut_after(waits, late, inner).await.transpose()?.is_none();
                        if more {
                            insert(&own, sql, after).await?;
                        }
                        Ok::<_, sqlx::Error>(())
                    })
                    .await;
                    (answer, cut)
                })
                .await
                .unwrap();
                let saved = [
                    case.saved(before).await,
                    case.saved(nested).await,
                    case.saved(after).await,
                ];
                let whole = match &answer {
                    Ok(()) => [true, !cut, more],
                    Err(_) => [false; 3],
                };
                let at = format!("cut at wait {waits}, {late:?} late, more work {more}");
                if saved != whole {
                    found.push(format!("{at}: answered {answer:?}, saved {saved:?}"));
                }
                for left in case.left_on(&pool).await {
                    found.push(format!("{at}: {left}"));
                }
                if !cut {
                    answer.unwrap();
                    break;
                }
                *(if answer.is_ok() {
                    &mut kept
                } else {
                    &mut refused
                }) += 1;
                assert!(waits + 1 < MOST_WAITS, "the write never ended");
            }
        }
    }
    case.drop_table().await;
    assert!(found.is_empty(), "{}", found.join("\n"));
    // Only a cut while the nested write is being kept cannot be undone alone.
    assert!(kept > refused, "kept {kept}, refused {refused}");
}

/// The request handles the timeout of its write and writes on, on the same connection.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_request_that_goes_on_after_its_write_was_cut_saves_what_it_writes_next() {
    let Some(case) = Case::new("public.cut_off_goes_on").await else {
        return;
    };
    let sql = case.insert();
    let mut found = Vec::new();
    for late in LATE {
        for waits in 0..MOST_WAITS {
            let pool = case.pool(PgPoolOptions::new()).await;
            let own = pool.clone();
            let next = Uuid::new_v4();
            let (cut, answer) = tokio::spawn(async move {
                let scope = OrgScope::for_company_unit(Uuid::new_v4());
                with_org_request_scope(&own, scope, async {
                    let first = in_write_tx(&own, insert(&own, sql, Uuid::new_v4()));
                    let cut = cut_after(waits, late, first).await.is_none();
                    (cut, insert(&own, sql, next).await)
                })
                .await
                .unwrap()
            })
            .await
            .unwrap();
            if answer.is_err() || !case.saved(next).await {
                found.push(format!(
                    "cut at wait {waits}, {late:?} late: answered {answer:?} and lost"
                ));
            }
            if !cut {
                break;
            }
            assert!(waits + 1 < MOST_WAITS, "the write never ended");
        }
    }
    case.drop_table().await;
    assert!(found.is_empty(), "{}", found.join("\n"));
}

/// Postgres refuses a nested write after a statement failed. Whoever ignores both errors must not
/// write on outside the transaction.
#[tokio::test]
async fn work_after_a_refused_nested_write_is_not_saved_on_its_own() {
    let Some(case) = Case::new("public.cut_off_refused").await else {
        return;
    };
    let sql = case.insert();
    let pool = case.pool(PgPoolOptions::new()).await;
    let [first, nested, after] = [(); 3].map(|()| Uuid::new_v4());
    let answer = in_write_tx(&pool, async {
        insert(&pool, sql, first).await?;
        assert!(insert(&pool, sql, first).await.is_err());
        assert!(in_write_tx(&pool, insert(&pool, sql, nested))
            .await
            .is_err());
        let _ = insert(&pool, sql, after).await;
        Ok::<_, sqlx::Error>(())
    })
    .await;
    let saved = [case.saved(first).await, case.saved(after).await];
    let left = case.left_on(&pool).await;
    case.drop_table().await;
    assert!(answer.is_err(), "nothing was saved, yet it answered Ok");
    assert_eq!((saved, left), ([false; 2], vec![]));
}

/// The driver's own transaction: `sqlx` 0.8 does not know of a `BEGIN` it was cut off from.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_checked_pool_closes_what_a_cut_begin_leaves() {
    let Some(case) = Case::new("public.cut_off_driver").await else {
        return;
    };
    let sql = case.insert();
    let (mut found, mut closed) = (Vec::new(), 0);
    for late in LATE {
        for waits in 0..MOST_WAITS {
            let pool = case
                .pool(close_unclean(PgPoolOptions::new(), &[]).unwrap())
                .await;
            let backend = "SELECT pg_backend_pid()";
            let first: i32 = sqlx::query_scalar(backend).fetch_one(&pool).await.unwrap();
            let own = pool.clone();
            let ended = tokio::spawn(cut_after(waits, late, async move {
                let mut tx = own.begin().await?;
                sqlx::query(sql)
                    .bind(Uuid::new_v4())
                    .execute(&mut *tx)
                    .await?;
                tx.commit().await
            }))
            .await
            .unwrap();
            for left in case.left_on(&pool).await {
                found.push(format!("cut at wait {waits}, {late:?} late: {left}"));
            }
            let now: i32 = sqlx::query_scalar(backend).fetch_one(&pool).await.unwrap();
            closed += usize::from(now != first);
            if let Some(answer) = ended {
                answer.unwrap();
                assert_eq!(now, first, "a clean connection is kept");
                break;
            }
            assert!(waits + 1 < MOST_WAITS, "the write never ended");
        }
    }
    case.drop_table().await;
    assert!(found.is_empty(), "{}", found.join("\n"));
    assert!(
        closed > 0,
        "no cut met the check; the driver may do this itself now"
    );
}

#[tokio::test]
async fn a_checked_pool_closes_a_connection_with_a_setting_left() {
    let Some(case) = Case::new("public.cut_off_setting").await else {
        return;
    };
    let pool = case
        .pool(close_unclean(PgPoolOptions::new(), &["app.of_the_host"]).unwrap())
        .await;
    for name in ["app.company_id", "app.actor", "app.of_the_host"] {
        sqlx::query("SELECT set_config($1, 'left', false)")
            .bind(name)
            .execute(&pool)
            .await
            .unwrap();
        let left: Option<String> = sqlx::query_scalar("SELECT current_setting($1, true)")
            .bind(name)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(left.unwrap_or_default(), "", "{name}");
    }
    case.drop_table().await;
}

#[test]
fn a_checked_pool_refuses_a_name_that_is_no_setting_of_an_application() {
    for wrong in [
        "",
        "app",
        "search_path",
        "app.",
        ".user",
        "app.user id",
        "app.user'",
        "app.1st",
    ] {
        let checked = close_unclean(PgPoolOptions::new(), &["app.user_id", wrong]);
        assert!(checked.is_err(), "`{wrong}` was accepted");
    }
}
