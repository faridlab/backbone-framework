//! The harness against a real Postgres. Needs `DATABASE_URL` naming a database whose user may
//! create databases; nothing else.

use backbone_testing::{HarnessError, TestDb};

static LEDGER: TestDb = TestDb::new(&["tests/fixtures/migrations"]);
static BROKEN: TestDb = TestDb::new(&["tests/fixtures/broken"]);

async fn memos(pool: &sqlx::PgPool) -> Vec<String> {
    sqlx::query_scalar("SELECT memo FROM ledger.entries ORDER BY id")
        .fetch_all(pool)
        .await
        .expect("read memos")
}

#[tokio::test]
async fn a_fresh_database_has_every_migration_applied() {
    let db = LEDGER.fresh().await.expect("fresh database");
    assert_eq!(memos(db.pool()).await, ["opening balance"]);
}

#[tokio::test]
async fn writes_in_one_test_database_are_invisible_to_another() {
    let a = LEDGER.fresh().await.expect("fresh database a");
    let b = LEDGER.fresh().await.expect("fresh database b");
    assert_ne!(a.name(), b.name());

    sqlx::query("INSERT INTO ledger.entries (memo) VALUES ('only in a')")
        .execute(a.pool())
        .await
        .expect("insert");

    assert_eq!(memos(a.pool()).await, ["opening balance", "only in a"]);
    assert_eq!(memos(b.pool()).await, ["opening balance"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn many_databases_can_be_cloned_at_once() {
    let handles: Vec<_> = (0..12)
        .map(|i| {
            tokio::spawn(async move {
                let db = LEDGER.fresh().await.expect("fresh database");
                sqlx::query("INSERT INTO ledger.entries (memo) VALUES ($1)")
                    .bind(format!("task {i}"))
                    .execute(db.pool())
                    .await
                    .expect("insert");
                memos(db.pool()).await.len()
            })
        })
        .collect();
    for handle in handles {
        assert_eq!(handle.await.expect("task"), 2);
    }
}

#[tokio::test]
async fn a_dropped_database_is_gone() {
    let name = {
        let db = LEDGER.fresh().await.expect("fresh database");
        db.name().to_owned()
    };
    let probe = LEDGER.fresh().await.expect("probe database");
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pg_database WHERE datname = $1)")
            .bind(&name)
            .fetch_one(probe.pool())
            .await
            .expect("query catalog");
    assert!(!exists, "{name} should have been dropped");
}

#[tokio::test]
async fn an_uncommitted_transaction_is_rolled_back() {
    let db = LEDGER.fresh().await.expect("fresh database");
    {
        let mut tx = db.begin().await.expect("begin");
        sqlx::query("INSERT INTO ledger.entries (memo) VALUES ('rolled back')")
            .execute(&mut *tx)
            .await
            .expect("insert");
    }
    assert_eq!(memos(db.pool()).await, ["opening balance"]);
}

#[tokio::test]
async fn a_failing_migration_names_its_file() {
    let Err(err) = BROKEN.fresh().await else {
        panic!("a broken migration must not yield a database");
    };
    match err {
        HarnessError::Migration { file, .. } => {
            assert!(
                file.ends_with("20260101000000_broken.up.sql"),
                "{}",
                file.display()
            );
        }
        other => panic!("expected a migration error, got {other}"),
    }
}
