//! The request's database pool, made visible to services that were composed with a default one.
//!
//! A module is tenant-agnostic: it is composed with one `PgPool` and never decides which tenant's
//! database a request belongs to. The composing service owns that routing, and its tenant router
//! inserts the pool chosen for the request into the request extensions. This module carries that
//! pool from the HTTP layer to the services without threading it through every signature:
//!
//! - [`bind_request_pool`] is a middleware that copies the inserted pool into a task-local for the
//!   whole handler future.
//! - [`current`] reads it back. A service resolves its database as
//!   `current().unwrap_or_else(|| self.pool.clone())`, so a mount without tenant routing behaves
//!   exactly as before and a request under a tenant mount reads and writes that tenant's database.
//! - [`with_pool_scope`] binds a pool for a future that runs outside a request (a scheduled job,
//!   a message consumer, a verdict dispatcher), so the same services resolve the right database
//!   there too.
//!
//! The binding is per task, not per process: concurrent requests each see their own pool, and a
//! binding ends when the future it wraps completes. Nested scopes shadow the outer one and restore
//! it on exit. Every module in one process shares this single task-local, so a host that binds a
//! pool once reaches every composed module's services.
//!
//! ```ignore
//! let app = Router::new()
//!     .route("/things", get(list_things))
//!     .layer(axum::middleware::from_fn(backbone_core::request_pool::bind_request_pool));
//!
//! // inside a service
//! let pool = backbone_core::request_pool::current().unwrap_or_else(|| self.pool.clone());
//! ```

use std::future::Future;

use axum::{body::Body, http::Request, middleware::Next, response::Response};
use backbone_orm::PgPool;

tokio::task_local! {
    static REQUEST_POOL: PgPool;
}

/// The pool this request's tenant router installed, if any.
///
/// `None` outside a request, outside [`with_pool_scope`], and for a request the composer did not
/// route to a specific database. Callers fall back to the pool they were composed with.
#[must_use]
pub fn current() -> Option<PgPool> {
    REQUEST_POOL.try_with(PgPool::clone).ok()
}

/// Middleware that binds the composer-inserted pool for the whole handler call.
///
/// Requests without an inserted pool pass straight through, with nothing bound.
pub async fn bind_request_pool(req: Request<Body>, next: Next) -> Response {
    match req.extensions().get::<PgPool>().cloned() {
        Some(pool) => REQUEST_POOL.scope(pool, next.run(req)).await,
        None => next.run(req).await,
    }
}

/// Run a future with `pool` bound as the request pool.
///
/// For work that calls module services outside an HTTP request, such as a scheduled job over one
/// tenant's database or a consumer of that tenant's events: inside `fut`, [`current`] answers
/// `pool`.
pub async fn with_pool_scope<F, O>(pool: PgPool, fut: F) -> O
where
    F: Future<Output = O>,
{
    REQUEST_POOL.scope(pool, fut).await
}

#[cfg(test)]
#[path = "request_pool_tests.rs"]
mod tests;
