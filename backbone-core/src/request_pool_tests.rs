//! Behaviour the composed modules rely on: the pool reaches the handler, stays out of the way when
//! none was inserted, and never leaks across scopes. A pool is told apart by its configured
//! connection limit; none of these tests opens a connection.

use axum::{
    body::Body,
    http::{Request, StatusCode},
    middleware::from_fn,
    routing::get,
    Router,
};
use backbone_orm::{PgPool, PgPoolOptions};
use tower::ServiceExt;

use super::{bind_request_pool, current, with_pool_scope};

fn pool_with_limit(limit: u32) -> PgPool {
    PgPoolOptions::new()
        .max_connections(limit)
        .connect_lazy("postgres://u:p@127.0.0.1:1/none")
        .expect("a lazy pool parses its url without connecting")
}

fn limit_of(pool: Option<PgPool>) -> Option<u32> {
    pool.map(|p| p.options().get_max_connections())
}

/// A handler that answers the limit of the pool it sees, or `none`.
async fn report_pool() -> String {
    // Cross an await point: the binding must hold for the whole future, not just its first poll.
    tokio::task::yield_now().await;
    limit_of(current()).map_or_else(|| "none".to_owned(), |n| n.to_string())
}

fn app() -> Router {
    Router::new()
        .route("/pool", get(report_pool))
        .layer(from_fn(bind_request_pool))
}

async fn body_text(app: Router, request: Request<Body>) -> (StatusCode, String) {
    let response = app.oneshot(request).await.expect("router is infallible");
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1024)
        .await
        .expect("body reads");
    (
        status,
        String::from_utf8(bytes.to_vec()).expect("utf8 body"),
    )
}

#[tokio::test]
async fn nothing_is_bound_outside_a_request() {
    assert!(current().is_none());
}

#[tokio::test]
async fn a_scope_binds_the_pool_for_its_future_only() {
    let seen = with_pool_scope(pool_with_limit(3), async {
        tokio::task::yield_now().await;
        limit_of(current())
    })
    .await;

    assert_eq!(seen, Some(3));
    assert!(current().is_none(), "the binding must end with the scope");
}

#[tokio::test]
async fn a_nested_scope_shadows_the_outer_one_and_restores_it() {
    let (inner, after_inner) = with_pool_scope(pool_with_limit(2), async {
        let inner = with_pool_scope(pool_with_limit(7), async { limit_of(current()) }).await;
        (inner, limit_of(current()))
    })
    .await;

    assert_eq!(inner, Some(7));
    assert_eq!(after_inner, Some(2));
}

#[tokio::test]
async fn the_middleware_binds_the_pool_the_router_inserted() {
    let mut request = Request::builder()
        .uri("/pool")
        .body(Body::empty())
        .expect("request builds");
    request.extensions_mut().insert(pool_with_limit(5));

    let (status, body) = body_text(app(), request).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, "5");
}

#[tokio::test]
async fn a_request_without_an_inserted_pool_passes_through_unbound() {
    let request = Request::builder()
        .uri("/pool")
        .body(Body::empty())
        .expect("request builds");

    let (status, body) = body_text(app(), request).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, "none");
}

#[tokio::test]
async fn concurrent_requests_each_see_their_own_pool() {
    let request_for = |limit: u32| {
        let mut request = Request::builder()
            .uri("/pool")
            .body(Body::empty())
            .expect("request builds");
        request.extensions_mut().insert(pool_with_limit(limit));
        request
    };

    let ((_, first), (_, second)) = tokio::join!(
        body_text(app(), request_for(4)),
        body_text(app(), request_for(9)),
    );

    assert_eq!(first, "4");
    assert_eq!(second, "9");
}
