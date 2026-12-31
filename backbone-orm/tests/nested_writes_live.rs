//! Live proof that a write keeps what its nested writes kept, and only that: whatever a nested write
//! answers, several levels deep, side by side, or timed out while it waits for a lock.
//!
//! Gated on `BACKBONE_ORM_RLS_DSN`, like the other live tests of this crate.

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use backbone_orm::org_scope::{execute_scoped, with_org_request_scope, OrgScope};
use backbone_orm::write_tx::in_write_tx;
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use uuid::Uuid;

type Done = Result<(), sqlx::Error>;

/// Long enough for every case here; reaching it means two writes wait for each other.
const STUCK: Duration = Duration::from_secs(10);

struct Case {
    pool: PgPool,
    table: &'static str,
}

impl Case {
    async fn new(table: &'static str) -> Option<Self> {
        let Ok(dsn) = std::env::var("BACKBONE_ORM_RLS_DSN") else {
            eprintln!("skipping: BACKBONE_ORM_RLS_DSN not set");
            return None;
        };
        let options = PgPoolOptions::new().max_connections(3);
        let pool = options.connect(&dsn).await.unwrap();
        sqlx::raw_sql(&format!(
            "DROP TABLE IF EXISTS {table}; CREATE TABLE {table} (id int PRIMARY KEY)"
        ))
        .execute(&pool)
        .await
        .unwrap();
        Some(Self { pool, table })
    }

    /// Boxed: writes nested in each other would make one large future.
    fn write<'a>(
        &'a self,
        work: impl Future<Output = Done> + 'a,
    ) -> Pin<Box<dyn Future<Output = Done> + 'a>> {
        Box::pin(in_write_tx(&self.pool, work))
    }

    async fn insert(&self, id: i32) -> Done {
        let sql = format!("INSERT INTO {} VALUES ($1)", self.table);
        execute_scoped(&self.pool, sqlx::query(&sql).bind(id)).await?;
        Ok(())
    }

    /// A statement the database refuses, whose error the caller of this ignores.
    async fn fail(&self) {
        let sql = format!("INSERT INTO {} VALUES (NULL)", self.table);
        let failed = execute_scoped(&self.pool, sqlx::query(&sql)).await;
        assert!(failed.is_err());
    }

    /// What was saved; the table goes.
    async fn saved(self) -> Vec<i32> {
        let ids = sqlx::query_scalar(&format!("SELECT id FROM {} ORDER BY id", self.table))
            .fetch_all(&self.pool)
            .await
            .unwrap();
        sqlx::raw_sql(&format!("DROP TABLE {}", self.table))
            .execute(&self.pool)
            .await
            .unwrap();
        ids
    }
}

/// A nested write that fails, tries another savepoint and answers its error, is undone alone. What it
/// still writes in between is undone with it.
#[tokio::test]
async fn a_nested_write_refused_a_savepoint_is_undone_alone() {
    let Some(case) = Case::new("public.nested_refused").await else {
        return;
    };
    let answer: Done = case
        .write(async {
            case.insert(1).await?;
            let step: Done = case
                .write(async {
                    case.insert(2).await?;
                    case.fail().await;
                    assert!(case.write(case.insert(20)).await.is_err());
                    assert!(case.insert(21).await.is_err(), "the step has failed");
                    Err(sqlx::Error::RowNotFound)
                })
                .await;
            assert!(step.is_err());
            case.insert(3).await
        })
        .await;
    answer.unwrap();
    assert_eq!(case.saved().await, [1, 3]);
}

/// The same step answering Ok is refused: it lost what it wrote. The write around it goes on.
#[tokio::test]
async fn a_nested_write_that_hides_its_failure_is_refused_and_not_the_one_around_it() {
    let Some(case) = Case::new("public.nested_hidden").await else {
        return;
    };
    let answer: Done = case
        .write(async {
            case.insert(1).await?;
            let step: Done = case
                .write(async {
                    case.insert(2).await?;
                    case.fail().await;
                    assert!(case.write(case.insert(20)).await.is_err());
                    Ok(())
                })
                .await;
            assert!(
                step.is_err(),
                "the step answered Ok for a write that is gone"
            );
            case.insert(3).await
        })
        .await;
    answer.unwrap();
    assert_eq!(case.saved().await, [1, 3]);
}

#[tokio::test]
async fn three_levels_down_only_the_failed_level_is_undone() {
    let Some(case) = Case::new("public.nested_levels").await else {
        return;
    };
    let answer: Done = case
        .write(async {
            case.insert(1).await?;
            let second = case.write(async {
                case.insert(2).await?;
                let third: Done = case
                    .write(async {
                        case.insert(3).await?;
                        case.fail().await;
                        assert!(case.write(case.insert(4)).await.is_err());
                        Err(sqlx::Error::RowNotFound)
                    })
                    .await;
                assert!(third.is_err());
                case.write(case.insert(5)).await?;
                case.insert(6).await
            });
            second.await?;
            case.insert(7).await
        })
        .await;
    answer.unwrap();
    assert_eq!(case.saved().await, [1, 2, 5, 6, 7]);
}

/// Two nested writes side by side, each with a nested write of its own; one of them fails.
#[tokio::test]
async fn nested_writes_side_by_side_keep_their_own_work() {
    let Some(case) = Case::new("public.nested_joined").await else {
        return;
    };
    let step = |id: i32, answer: Done| {
        let case = &case;
        case.write(async move {
            case.insert(id).await?;
            case.write(case.insert(id + 1)).await?;
            case.insert(id + 2).await?;
            answer
        })
    };
    let work = case.write(async {
        let (a, b, c) = tokio::join!(
            step(10, Ok(())),
            step(20, Err(sqlx::Error::RowNotFound)),
            step(30, Ok(()))
        );
        assert!(b.is_err());
        a.and(c)
    });
    let answer: Done = tokio::time::timeout(STUCK, work).await.unwrap();
    answer.unwrap();
    assert_eq!(case.saved().await, [10, 11, 12, 30, 31, 32]);
}

/// Two writes of one request side by side, with no write around them: both are transactions of their own
/// on the request's one connection.
#[tokio::test]
async fn writes_of_one_request_side_by_side_are_both_saved() {
    let Some(case) = Case::new("public.nested_request").await else {
        return;
    };
    let write = |id: i32, answer: Done| {
        let case = &case;
        case.write(async move {
            case.insert(id).await?;
            case.write(case.insert(id + 1)).await?;
            answer
        })
    };
    let scope = OrgScope::for_company_unit(Uuid::new_v4());
    let request = with_org_request_scope(&case.pool, scope, async {
        tokio::join!(
            write(10, Ok(())),
            write(20, Err(sqlx::Error::RowNotFound)),
            write(30, Ok(()))
        )
    });
    let (a, b, c) = tokio::time::timeout(STUCK, request).await.unwrap().unwrap();
    a.and(c).unwrap();
    assert!(b.is_err());
    assert_eq!(case.saved().await, [10, 11, 30, 31]);
}

/// The nested write's statement fails after nobody waits for it any more. The write around it did
/// nothing wrong and must not be handed that error.
#[tokio::test]
async fn a_nested_write_timed_out_at_a_lock_keeps_its_late_error_to_itself() {
    let Some(case) = Case::new("public.nested_late").await else {
        return;
    };
    case.insert(0).await.unwrap();
    let mut holder = case.pool.begin().await.unwrap();
    sqlx::query("SELECT id FROM public.nested_late WHERE id = 0 FOR UPDATE")
        .execute(&mut *holder)
        .await
        .unwrap();
    let answer: Done = case
        .write(async {
            let limit = sqlx::query("SET LOCAL lock_timeout = '200ms'");
            execute_scoped(&case.pool, limit).await?;
            case.insert(1).await?;
            let nested = case.write(async {
                let gone = sqlx::query("DELETE FROM public.nested_late WHERE id = 0");
                execute_scoped(&case.pool, gone).await?;
                Ok::<_, sqlx::Error>(())
            });
            let cut = tokio::time::timeout(Duration::from_millis(50), nested).await;
            assert!(cut.is_err(), "the lock is held, so the nested write waits");
            case.insert(2).await
        })
        .await;
    answer.unwrap();
    holder.rollback().await.unwrap();
    assert_eq!(case.saved().await, [0, 1, 2]);
}

/// A nested write cut while a statement beside it is using the connection cannot be undone alone: that
/// statement is part of it by then. The whole write is refused rather than saved without the statement.
#[tokio::test]
async fn a_nested_write_cut_under_a_statement_beside_it_refuses_the_whole_write() {
    let Some(case) = Case::new("public.nested_beside").await else {
        return;
    };
    let answer: Done = case
        .write(async {
            case.insert(1).await?;
            let nested = case.write(async {
                case.insert(2).await?;
                std::future::pending::<Done>().await
            });
            let beside = async {
                tokio::time::sleep(Duration::from_millis(50)).await;
                let slow = "INSERT INTO public.nested_beside SELECT 3 FROM pg_sleep(0.3)";
                execute_scoped(&case.pool, sqlx::query(slow)).await?;
                case.insert(4).await
            };
            let (cut, beside) = tokio::join!(
                tokio::time::timeout(Duration::from_millis(150), nested),
                beside
            );
            assert!(cut.is_err());
            beside
        })
        .await;
    assert!(
        answer.is_err(),
        "it answered Ok for a write that is not whole"
    );
    assert_eq!(case.saved().await, [0; 0]);
}

/// Cut together, two levels are undone together, and alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_nested_write_cut_inside_a_write_nested_in_it_is_undone_alone() {
    let Some(case) = Case::new("public.nested_two_cut").await else {
        return;
    };
    let answer: Done = case
        .write(async {
            case.insert(1).await?;
            let nested = case.write(async {
                case.insert(2).await?;
                case.write(async {
                    case.insert(3).await?;
                    std::future::pending::<Done>().await
                })
                .await
            });
            let cut = tokio::time::timeout(Duration::from_millis(50), nested).await;
            assert!(cut.is_err());
            case.write(case.insert(4)).await?;
            case.insert(5).await
        })
        .await;
    answer.unwrap();
    assert_eq!(case.saved().await, [1, 4, 5]);
}

/// A statement of the request, outside any write, fails after nobody waits for it any more. The write
/// that begins next must neither get that error nor leave its own transaction open.
#[tokio::test]
async fn a_write_begun_after_a_statement_was_cut_does_not_get_its_late_error() {
    let Some(case) = Case::new("public.nested_plain_late").await else {
        return;
    };
    case.insert(0).await.unwrap();
    let mut holder = case.pool.begin().await.unwrap();
    sqlx::query("SELECT id FROM public.nested_plain_late WHERE id = 0 FOR UPDATE")
        .execute(&mut *holder)
        .await
        .unwrap();
    let scope = OrgScope::for_company_unit(Uuid::new_v4());
    let answers = with_org_request_scope(&case.pool, scope, async {
        let limit = sqlx::query("SELECT set_config('lock_timeout', '200ms', false)");
        execute_scoped(&case.pool, limit).await?;
        let gone = sqlx::query("DELETE FROM public.nested_plain_late WHERE id = 0");
        let statement = execute_scoped(&case.pool, gone);
        let cut = tokio::time::timeout(Duration::from_millis(50), statement).await;
        assert!(cut.is_err(), "the lock is held, so the statement waits");
        case.write(case.insert(1)).await?;
        case.insert(2).await
    })
    .await
    .unwrap();
    answers.unwrap();
    holder.rollback().await.unwrap();
    assert_eq!(case.saved().await, [0, 1, 2]);
}
