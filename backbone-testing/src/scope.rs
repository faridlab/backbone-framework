//! Runs test code inside the ambient org scope a composing service binds per request.

use std::future::Future;

use backbone_orm::org_scope::{with_org_request_scope, OrgScope};
use sqlx::PgPool;
use uuid::Uuid;

/// Runs `f` with the single-company org scope bound, the same scope a composing service
/// resolves and binds for a request of `company`. Module reads and writes that ride the
/// ambient scope see only `company`'s rows inside `f`.
///
/// # Errors
///
/// The database error when the scoped connection could not be opened or bound.
pub async fn in_company_scope<F, R>(pool: &PgPool, company: Uuid, f: F) -> Result<R, sqlx::Error>
where
    F: Future<Output = R>,
{
    with_org_request_scope(pool, OrgScope::for_company_unit(company), f).await
}
