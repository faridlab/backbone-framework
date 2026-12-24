//! Live proof that a write transaction dropped at any point leaves nothing open.
//!
//! A server drops a request's future when its client hangs up. If that returned a connection with
//! an open transaction to the pool, the next user of it would wait on its locks or have its own
//! write rolled back.
//!
//! Gated on `BACKBONE_ORM_RLS_DSN`, like the other live tests of this crate.

use std::future::{poll_fn, Future};
use std::task::Poll;

use backbone_orm::write_tx::in_write_tx;
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;

/// Runs `work` until it has waited `waits` times and then drops it. `None` when it was dropped.
async fn dropped_after<F: Future>(waits: usize, work: F) -> Option<F::Output> {
    let mut work = Box::pin(work);
    let mut waited = 0;
    poll_fn(|cx| match work.as_mut().poll(cx) {
        Poll::Ready(output) => Poll::Ready(Some(output)),
        Poll::Pending => {
            waited += 1;
            if waited > waits {
                Poll::Ready(None)
            } else {
                Poll::Pending
            }
        }
    })
    .await
}

async fn transaction_id(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT txid_current()")
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_write_dropped_at_any_point_leaves_no_transaction_open() {
    let Ok(dsn) = std::env::var("BACKBONE_ORM_RLS_DSN") else {
        eprintln!("skipping: BACKBONE_ORM_RLS_DSN not set");
        return;
    };
    // One connection, so that the check below gets the one the dropped write used.
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .connect(&dsn)
        .await
        .unwrap();

    let mut left_open = Vec::new();
    let mut finished = false;
    for waits in 0..100 {
        let write = in_write_tx(&pool, async {
            let tx = backbone_orm::write_tx::current_write_tx().unwrap();
            sqlx::query("SELECT txid_current()")
                .execute(&mut *tx.conn().await)
                .await?;
            Ok::<_, sqlx::Error>(())
        });
        if let Some(result) = dropped_after(waits, write).await {
            result.unwrap();
            finished = true;
            break;
        }
        // Two statements share a transaction id only inside one open transaction.
        if transaction_id(&pool).await == transaction_id(&pool).await {
            left_open.push(waits);
            pool.acquire().await.unwrap().close().await.unwrap();
        }
    }

    assert!(finished, "the write must finish once it is not dropped");
    assert!(
        left_open.is_empty(),
        "left a transaction open when dropped after {left_open:?} waits"
    );
}
