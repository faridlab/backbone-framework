//! Live proof of the `Idempotency-Key` middleware (feature `axum`): one key, one write.
//!
//! Gated on `BACKBONE_AUTH_IDEMPOTENCY_DSN` (a superuser DSN to a maintenance database). Every
//! test creates its own database from it and drops it at the end.

#![cfg(feature = "axum")]

use axum::{
    body::{to_bytes, Body},
    extract::State,
    http::{header, Request, StatusCode},
    middleware::from_fn_with_state,
    response::Response,
    routing::post,
    Router,
};
use backbone_auth::{
    idempotency_middleware, migrate_idempotency, CompanyVerifier, IdempotencyState,
};
use jsonwebtoken::{encode, EncodingKey, Header};
use sqlx::{postgres::PgPoolOptions, PgPool};
use std::{
    future::{poll_fn, Future},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    task::Poll,
    time::Duration,
};
use tokio::sync::Notify;
use tower::ServiceExt;
use uuid::Uuid;

const SECRET: &[u8] = b"idempotency-live-framework-test-secret";

/// A disposable database with nothing in it.
struct TestDb {
    admin: PgPool,
    pool: PgPool,
    name: String,
}

impl TestDb {
    async fn create() -> Option<Self> {
        let Ok(dsn) = std::env::var("BACKBONE_AUTH_IDEMPOTENCY_DSN") else {
            eprintln!("skipped: BACKBONE_AUTH_IDEMPOTENCY_DSN is not set");
            return None;
        };
        let name = format!("idempotency_live_{}", Uuid::new_v4().simple());
        let admin = PgPoolOptions::new()
            .max_connections(1)
            .connect(&dsn)
            .await
            .unwrap();
        sqlx::raw_sql(&format!("CREATE DATABASE {name}"))
            .execute(&admin)
            .await
            .unwrap();
        let (server, _) = dsn.rsplit_once('/').unwrap();
        let pool = PgPoolOptions::new()
            .max_connections(4)
            .connect(&format!("{server}/{name}"))
            .await
            .unwrap();
        Some(Self { admin, pool, name })
    }

    async fn drop(self) {
        self.pool.close().await;
        sqlx::raw_sql(&format!("DROP DATABASE {} WITH (FORCE)", self.name))
            .execute(&self.admin)
            .await
            .unwrap();
    }
}

/// The write behind the middleware: counts its runs and answers with the number of the run.
#[derive(Clone, Default)]
struct Writes {
    runs: Arc<AtomicUsize>,
    started: Arc<Notify>,
    /// When set, a run waits here before it answers.
    hold: Option<Arc<Notify>>,
    failures: usize,
    padding: usize,
}

impl Writes {
    fn count(&self) -> usize {
        self.runs.load(Ordering::SeqCst)
    }
}

async fn write(State(writes): State<Writes>) -> (StatusCode, String) {
    let run = writes.runs.fetch_add(1, Ordering::SeqCst) + 1;
    writes.started.notify_one();
    if let Some(hold) = &writes.hold {
        hold.notified().await;
    }
    if run <= writes.failures {
        return (StatusCode::UNPROCESSABLE_ENTITY, "refused".into());
    }
    let padding = "x".repeat(writes.padding);
    (StatusCode::CREATED, format!("run {run}{padding}"))
}

fn app(pool: &PgPool, writes: &Writes) -> Router {
    let state = IdempotencyState::new(CompanyVerifier::hs256(SECRET), pool.clone());
    Router::new()
        .route("/things", post(write))
        .with_state(writes.clone())
        .layer(from_fn_with_state(state, idempotency_middleware))
}

fn token(user: &str, company: Option<Uuid>) -> String {
    let mut claims = serde_json::json!({ "sub": user, "exp": 4_102_444_800_u64, "aud": "app" });
    if let Some(company) = company {
        claims["company_id"] = company.to_string().into();
    }
    let key = EncodingKey::from_secret(SECRET);
    encode(&Header::default(), &claims, &key).unwrap()
}

fn request(token: &str, key: &str) -> Request<Body> {
    Request::post("/things")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header("Idempotency-Key", key)
        .body(Body::empty())
        .unwrap()
}

async fn send(app: &Router, token: &str, key: &str) -> Response {
    app.clone().oneshot(request(token, key)).await.unwrap()
}

async fn text(response: Response) -> String {
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    String::from_utf8(bytes.to_vec()).unwrap()
}

#[tokio::test]
async fn a_retry_by_a_user_whose_token_names_no_company_is_replayed() {
    let Some(db) = TestDb::create().await else {
        return;
    };
    migrate_idempotency(&db.pool).await.unwrap();
    let writes = Writes::default();
    let app = app(&db.pool, &writes);
    let ann = token("ann", None);

    assert_eq!(text(send(&app, &ann, "k").await).await, "run 1");
    let again = send(&app, &ann, "k").await;

    assert_eq!(again.status(), StatusCode::CREATED);
    assert_eq!(again.headers()["idempotent-replay"], "true");
    assert_eq!(text(again).await, "run 1");
    assert_eq!(writes.count(), 1);
    db.drop().await;
}

#[tokio::test]
async fn the_same_key_from_another_user_or_company_is_another_write() {
    let Some(db) = TestDb::create().await else {
        return;
    };
    migrate_idempotency(&db.pool).await.unwrap();
    let writes = Writes::default();
    let app = app(&db.pool, &writes);
    let company = Uuid::new_v4();

    for token in [
        token("ann", None),
        token("bob", None),
        token("ann", Some(company)),
        token("ann", Some(Uuid::new_v4())),
        // Not a new write: a company's keys are shared by its users.
        token("bob", Some(company)),
    ] {
        assert_eq!(send(&app, &token, "k").await.status(), StatusCode::CREATED);
    }

    assert_eq!(writes.count(), 4);
    db.drop().await;
}

#[tokio::test]
async fn a_retry_while_the_first_request_still_runs_does_not_write_again() {
    let Some(db) = TestDb::create().await else {
        return;
    };
    migrate_idempotency(&db.pool).await.unwrap();
    let hold = Arc::new(Notify::new());
    let writes = Writes {
        hold: Some(hold.clone()),
        ..Writes::default()
    };
    let app = app(&db.pool, &writes);
    let ann = token("ann", Some(Uuid::new_v4()));

    let first = tokio::spawn(app.clone().oneshot(request(&ann, "k")));
    writes.started.notified().await;
    let overlapping = tokio::time::timeout(Duration::from_secs(5), send(&app, &ann, "k"))
        .await
        .expect("a retry must be answered while the first request runs");
    assert_eq!(overlapping.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert!(overlapping.headers().contains_key(header::RETRY_AFTER));

    hold.notify_one();
    assert_eq!(text(first.await.unwrap().unwrap()).await, "run 1");
    assert_eq!(text(send(&app, &ann, "k").await).await, "run 1");
    assert_eq!(writes.count(), 1);
    db.drop().await;
}

#[tokio::test]
async fn a_refused_write_can_be_sent_again_with_its_key() {
    let Some(db) = TestDb::create().await else {
        return;
    };
    migrate_idempotency(&db.pool).await.unwrap();
    let writes = Writes {
        failures: 1,
        ..Writes::default()
    };
    let app = app(&db.pool, &writes);
    let ann = token("ann", None);

    let refused = send(&app, &ann, "k").await;
    assert_eq!(refused.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(text(refused).await, "refused");
    assert_eq!(text(send(&app, &ann, "k").await).await, "run 2");
    db.drop().await;
}

#[tokio::test]
async fn a_request_dropped_before_it_answered_gives_its_key_back() {
    let Some(db) = TestDb::create().await else {
        return;
    };
    migrate_idempotency(&db.pool).await.unwrap();
    let hold = Arc::new(Notify::new());
    let writes = Writes {
        hold: Some(hold.clone()),
        ..Writes::default()
    };
    let app = app(&db.pool, &writes);
    let ann = token("ann", None);

    let first = tokio::spawn(app.clone().oneshot(request(&ann, "k")));
    writes.started.notified().await;
    first.abort();
    assert!(first.await.unwrap_err().is_cancelled());

    hold.notify_one();
    let mut answer = send(&app, &ann, "k").await;
    // The key is given back in the background.
    for _ in 0..50 {
        if answer.status() != StatusCode::SERVICE_UNAVAILABLE {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        answer = send(&app, &ann, "k").await;
    }
    assert_eq!(text(answer).await, "run 2");
    db.drop().await;
}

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

/// The handler here answers without waiting, so every wait is one of the middleware's own.
#[tokio::test]
async fn a_client_that_hangs_up_at_any_point_gets_one_write_and_its_answer() {
    let Some(db) = TestDb::create().await else {
        return;
    };
    migrate_idempotency(&db.pool).await.unwrap();
    let ann = token("ann", None);

    for waits in 0..100 {
        let writes = Writes::default();
        let app = app(&db.pool, &writes);
        let key = format!("k{waits}");
        let finished = dropped_after(waits, send(&app, &ann, &key)).await.is_some();

        let mut answer = send(&app, &ann, &key).await;
        for _ in 0..50 {
            if answer.status() != StatusCode::SERVICE_UNAVAILABLE {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
            answer = send(&app, &ann, &key).await;
        }
        assert_eq!(answer.status(), StatusCode::CREATED, "after {waits} waits");
        assert_eq!(writes.count(), 1, "after {waits} waits");
        if finished {
            db.drop().await;
            return;
        }
    }
    panic!("the request must finish once it is not dropped");
}

#[tokio::test]
async fn a_client_that_hangs_up_on_a_refused_write_does_not_keep_its_key() {
    let Some(db) = TestDb::create().await else {
        return;
    };
    migrate_idempotency(&db.pool).await.unwrap();
    let ann = token("ann", None);
    let writes = Writes {
        failures: usize::MAX,
        ..Writes::default()
    };
    let app = app(&db.pool, &writes);

    for waits in 0..100 {
        let key = format!("k{waits}");
        let finished = dropped_after(waits, send(&app, &ann, &key)).await.is_some();
        tokio::time::sleep(Duration::from_millis(100)).await;
        let held: i64 = sqlx::query_scalar("SELECT count(*) FROM public.idempotency_requests")
            .fetch_one(&db.pool)
            .await
            .unwrap();
        assert_eq!(held, 0, "after {waits} waits");
        if finished {
            db.drop().await;
            return;
        }
    }
    panic!("the request must finish once it is not dropped");
}

#[tokio::test]
async fn a_key_held_by_a_crashed_process_is_taken_over_after_a_while() {
    let Some(db) = TestDb::create().await else {
        return;
    };
    migrate_idempotency(&db.pool).await.unwrap();
    let writes = Writes::default();
    let app = app(&db.pool, &writes);
    let company = Uuid::new_v4();
    let ann = token("ann", Some(company));
    sqlx::query(
        "INSERT INTO public.idempotency_requests (company_id, key, claim) VALUES ($1, 'k', $2)",
    )
    .bind(company)
    .bind(Uuid::new_v4())
    .execute(&db.pool)
    .await
    .unwrap();

    let held = send(&app, &ann, "k").await;
    assert_eq!(held.status(), StatusCode::SERVICE_UNAVAILABLE);
    sqlx::query("UPDATE public.idempotency_requests SET created_at = now() - interval '1 hour'")
        .execute(&db.pool)
        .await
        .unwrap();
    assert_eq!(text(send(&app, &ann, "k").await).await, "run 1");
    db.drop().await;
}

#[tokio::test]
async fn a_large_answer_arrives_whole_and_is_replayed_whole() {
    let Some(db) = TestDb::create().await else {
        return;
    };
    migrate_idempotency(&db.pool).await.unwrap();
    let writes = Writes {
        padding: 100 * 1024,
        ..Writes::default()
    };
    let app = app(&db.pool, &writes);
    let ann = token("ann", Some(Uuid::new_v4()));

    let first = text(send(&app, &ann, "k").await).await;
    assert_eq!(first.len(), "run 1".len() + writes.padding);
    assert_eq!(text(send(&app, &ann, "k").await).await, first);
    db.drop().await;
}

#[tokio::test]
async fn without_its_table_a_keyed_write_is_refused_and_not_run_unprotected() {
    let Some(db) = TestDb::create().await else {
        return;
    };
    let writes = Writes::default();
    let app = app(&db.pool, &writes);

    let answer = send(&app, &token("ann", Some(Uuid::new_v4())), "k").await;

    assert_eq!(answer.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(writes.count(), 0);
    db.drop().await;
}

#[tokio::test]
async fn the_table_of_an_earlier_version_is_upgraded_and_keeps_its_answers() {
    let Some(db) = TestDb::create().await else {
        return;
    };
    let company = Uuid::new_v4();
    sqlx::raw_sql(&format!(
        "CREATE TABLE public.idempotency_requests ( \
             company_id uuid NOT NULL, key text NOT NULL, status_code int NOT NULL, \
             body text NOT NULL, created_at timestamptz NOT NULL DEFAULT now(), \
             PRIMARY KEY (company_id, key)); \
         INSERT INTO public.idempotency_requests VALUES ('{company}', 'old', 201, 'kept');"
    ))
    .execute(&db.pool)
    .await
    .unwrap();

    migrate_idempotency(&db.pool).await.unwrap();
    migrate_idempotency(&db.pool).await.unwrap();

    let writes = Writes::default();
    let app = app(&db.pool, &writes);
    let ann = token("ann", Some(company));
    assert_eq!(text(send(&app, &ann, "old").await).await, "kept");
    assert_eq!(text(send(&app, &ann, "new").await).await, "run 1");
    db.drop().await;
}
