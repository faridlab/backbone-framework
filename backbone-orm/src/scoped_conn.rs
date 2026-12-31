//! Typed tenancy handles: the request scope's connection as a value the compiler tracks.
//!
//! The org request scope ([`crate::org_scope`]) and the legacy company scope
//! ([`crate::company_scope`]) carry the fence on one request-dedicated connection, published as a
//! task-local. The database fence (row level security) is what isolates tenants; the task-local
//! only decides which connection a statement runs on. Three mistakes have repeatedly sent a
//! statement to the wrong connection, and each one was found by a crash or a live probe rather
//! than by the compiler:
//!
//! - **A bare-pool statement.** `query.execute(&self.pool)` draws a fresh pool connection that
//!   carries no fence variables, so row level security hides every row and a verb answers "not
//!   found" for a record that exists.
//! - **Connection shadowing.** A statement runs on a different connection than the one the scope
//!   bound (a nested scope of another kind made its own connection current, or a service opened
//!   its own transaction), and that connection carries none of the scope's variables.
//! - **Double nesting.** A helper that opens its own scope is called from inside a scope, which
//!   used to cost a second connection and a second stack frame of several hundred kilobytes.
//!
//! This module turns the first two into compile errors and the third into a typed refusal:
//!
//! - [`ScopedConn`] is a handle on exactly the connection a scope bound. It has no public
//!   constructor; only the scope entry points mint one, and they lend it to their body as
//!   `&ScopedConn`, so it can neither be forged nor outlive the scope (a spawned task cannot take
//!   it). A module verb that takes `&ScopedConn` cannot be handed a pool.
//! - [`ScopedPool`] is what a module service holds instead of a `PgPool`. It is not an sqlx
//!   executor, so `query.execute(&self.pool)` stops compiling; its statement methods ride the
//!   ambient scope when one is bound and run plainly on the pool otherwise, the tenant-agnostic
//!   contract of ADR-0029. The bare pool stays reachable only by name, through
//!   [`ScopedPool::unfenced_pool`].
//! - [`enter_org_scope`] never nests: entering the scope already in force joins it, and entering
//!   a different scope while one is bound is refused with [`ScopeError::NestedScope`].
//!
//! The existing helpers (`execute_scoped(pool, query)` and the `fetch_*_scoped` family) keep
//! working unchanged; the types here are the preferred surface for new and migrated code.
//!
//! # What the compiler now refuses
//!
//! A module service holding a [`ScopedPool`] cannot run a statement on the bare pool:
//!
//! ```compile_fail,E0277
//! use backbone_orm::scoped_conn::ScopedPool;
//!
//! async fn set_state(pool: &ScopedPool, id: uuid::Uuid) -> Result<(), sqlx::Error> {
//!     sqlx::query("UPDATE digest.digests SET state = 'paused' WHERE id = $1")
//!         .bind(id)
//!         .execute(pool) // a ScopedPool is not an sqlx executor
//!         .await?;
//!     Ok(())
//! }
//! ```
//!
//! The same statement through the pool's own method compiles, and rides the request scope:
//!
//! ```no_run
//! use backbone_orm::scoped_conn::ScopedPool;
//!
//! async fn set_state(pool: &ScopedPool, id: uuid::Uuid) -> Result<(), sqlx::Error> {
//!     pool.execute(
//!         sqlx::query("UPDATE digest.digests SET state = 'paused' WHERE id = $1").bind(id),
//!     )
//!     .await?;
//!     Ok(())
//! }
//! ```
//!
//! A verb that demands a scoped connection cannot be handed a pool:
//!
//! ```compile_fail,E0308
//! use backbone_orm::scoped_conn::ScopedConn;
//! use backbone_orm::PgPool;
//!
//! async fn set_state(conn: &ScopedConn, id: uuid::Uuid) -> Result<(), sqlx::Error> {
//!     conn.execute(sqlx::query("UPDATE t SET state = 'paused' WHERE id = $1").bind(id)).await?;
//!     Ok(())
//! }
//!
//! async fn caller(pool: &PgPool) {
//!     let _ = set_state(pool, uuid::Uuid::nil()).await; // a pool is not a scoped connection
//! }
//! ```
//!
//! A scoped connection cannot be built outside the scope entry points:
//!
//! ```compile_fail,E0451
//! use backbone_orm::scoped_conn::ScopedConn;
//!
//! fn forge(holder: std::sync::Arc<tokio::sync::Mutex<sqlx::pool::PoolConnection<sqlx::Postgres>>>) -> ScopedConn {
//!     ScopedConn { holder }
//! }
//! ```
//!
//! And it cannot leave the scope that lent it, so a spawned task (which has no ambient scope)
//! cannot run statements on a connection whose fence is about to be reset:
//!
//! ```compile_fail,E0521
//! use backbone_orm::org_scope::OrgScope;
//! use backbone_orm::scoped_conn::{enter_org_scope, ScopedConn};
//! use backbone_orm::PgPool;
//!
//! async fn relay(pool: &PgPool, scope: OrgScope) {
//!     let _ = enter_org_scope(pool, scope, async |conn: &ScopedConn| {
//!         tokio::spawn(async move { conn.execute(sqlx::query("SELECT 1")).await });
//!     })
//!     .await;
//! }
//! ```
//!
//! The spawned task's sanctioned shape carries the scope as a value and enters it itself:
//!
//! ```no_run
//! use backbone_orm::org_scope::OrgScope;
//! use backbone_orm::scoped_conn::{enter_org_scope, ScopedConn};
//! use backbone_orm::PgPool;
//!
//! async fn relay(pool: PgPool, scope: OrgScope) {
//!     tokio::spawn(async move {
//!         enter_org_scope(&pool, scope, async |conn: &ScopedConn| {
//!             conn.execute(sqlx::query("SELECT 1")).await
//!         })
//!         .await
//!     });
//! }
//! ```

use std::ops::{Deref, DerefMut};
use std::sync::Arc;

use sqlx::pool::PoolConnection;
use sqlx::postgres::{PgArguments, PgQueryResult, PgRow};
use sqlx::query::{Query, QueryAs};
use sqlx::{FromRow, PgConnection, PgPool, Postgres};
use tokio::sync::{Mutex, MutexGuard, OwnedMutexGuard};

use crate::audit_context::RequestAuditContext;
use crate::org_scope::OrgScope;

/// The request connection a scope bound, shared between the scope and every statement in it.
type Holder = Arc<Mutex<PoolConnection<Postgres>>>;

/// Why a typed scope operation refused to run.
#[derive(Debug, thiserror::Error)]
pub enum ScopeError {
    /// The operation needs a request scope, and none is bound to this task. Outside a request
    /// (a job, a relay, a boot path) enter one with [`enter_org_scope`] from the task's root.
    #[error("no request scope is bound to this task")]
    NotInScope,
    /// A request scope is already bound and is not the one asked for. Entering it would nest a
    /// second scope (a second connection and a second stack frame); the typed entry refuses.
    /// Act inside the ambient scope, or enter the other scope from a task of its own.
    #[error("a different request scope is already bound to this task; scopes do not nest")]
    NestedScope,
    /// The ambient org scope was opened on another pool. With a database per tenant that is
    /// another tenant's connection, which must never serve this pool's statements.
    #[error("the ambient request scope belongs to another database pool")]
    OtherDatabase,
    /// Acquiring the request connection or binding the fence variables failed.
    #[error("opening the request scope failed: {0}")]
    Database(#[from] sqlx::Error),
}

/// A handle on the connection a request scope bound, carrying that scope's fence variables.
///
/// Only the scope entry points mint one ([`enter_org_scope`], [`enter_org_scope_and_audit`],
/// [`join_scope`] and [`ScopedPool::scoped`]), and they lend it to their body as `&ScopedConn`:
/// it cannot be forged, cloned or moved out of the scope. Every statement run through it lands on
/// the scoped connection, whatever another scope nested inside has made the task's current
/// request connection, so the scope a verb was given is the scope its statements see.
///
/// A write transaction opened inside the scope ([`in_write_tx`](crate::write_tx::in_write_tx))
/// begins on this same connection, so statements through the handle join it.
pub struct ScopedConn {
    holder: Holder,
}

impl std::fmt::Debug for ScopedConn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScopedConn").finish_non_exhaustive()
    }
}

/// The scoped connection, locked for one statement or a short run of them. Dereferences to the
/// Postgres connection, so any sqlx call can run on it: `query.fetch_one(&mut *conn.lock().await)`.
///
/// Do not hold the guard across a call that runs other scoped statements (a repository method, a
/// write transaction, another verb): they lock the same connection and would wait for it.
pub struct ScopedConnGuard<'a>(MutexGuard<'a, PoolConnection<Postgres>>);

impl Deref for ScopedConnGuard<'_> {
    type Target = PgConnection;
    fn deref(&self) -> &PgConnection {
        &self.0
    }
}

impl DerefMut for ScopedConnGuard<'_> {
    fn deref_mut(&mut self) -> &mut PgConnection {
        &mut self.0
    }
}

impl ScopedConn {
    /// Lock the scoped connection to run statements on it directly.
    pub async fn lock(&self) -> ScopedConnGuard<'_> {
        ScopedConnGuard(crate::write_tx::lock_for_statement(&self.holder).await)
    }

    /// Run a write or DDL statement on the scoped connection.
    ///
    /// # Errors
    /// The statement's database error, including a row level security refusal.
    pub async fn execute(
        &self,
        query: Query<'_, Postgres, PgArguments>,
    ) -> Result<PgQueryResult, sqlx::Error> {
        query.execute(&mut *self.lock().await).await
    }

    /// Fetch every row of an untyped query on the scoped connection.
    ///
    /// # Errors
    /// The statement's database error.
    pub async fn fetch_all(
        &self,
        query: Query<'_, Postgres, PgArguments>,
    ) -> Result<Vec<PgRow>, sqlx::Error> {
        query.fetch_all(&mut *self.lock().await).await
    }

    /// Fetch at most one row of an untyped query on the scoped connection.
    ///
    /// # Errors
    /// The statement's database error.
    pub async fn fetch_optional(
        &self,
        query: Query<'_, Postgres, PgArguments>,
    ) -> Result<Option<PgRow>, sqlx::Error> {
        query.fetch_optional(&mut *self.lock().await).await
    }

    /// Fetch exactly one row of an untyped query on the scoped connection.
    ///
    /// # Errors
    /// The statement's database error, or `RowNotFound` when the fence hides the row.
    pub async fn fetch_one(
        &self,
        query: Query<'_, Postgres, PgArguments>,
    ) -> Result<PgRow, sqlx::Error> {
        query.fetch_one(&mut *self.lock().await).await
    }

    /// Fetch every row of a typed query on the scoped connection.
    ///
    /// # Errors
    /// The statement's database error, or a decode error.
    pub async fn fetch_all_as<T>(
        &self,
        query: QueryAs<'_, Postgres, T, PgArguments>,
    ) -> Result<Vec<T>, sqlx::Error>
    where
        T: for<'r> FromRow<'r, PgRow> + Send + Unpin,
    {
        query.fetch_all(&mut *self.lock().await).await
    }

    /// Fetch at most one row of a typed query on the scoped connection.
    ///
    /// # Errors
    /// The statement's database error, or a decode error.
    pub async fn fetch_optional_as<T>(
        &self,
        query: QueryAs<'_, Postgres, T, PgArguments>,
    ) -> Result<Option<T>, sqlx::Error>
    where
        T: for<'r> FromRow<'r, PgRow> + Send + Unpin,
    {
        query.fetch_optional(&mut *self.lock().await).await
    }

    /// Fetch exactly one row of a typed query on the scoped connection.
    ///
    /// # Errors
    /// The statement's database error, `RowNotFound` when the fence hides the row, or a decode
    /// error.
    pub async fn fetch_one_as<T>(
        &self,
        query: QueryAs<'_, Postgres, T, PgArguments>,
    ) -> Result<T, sqlx::Error>
    where
        T: for<'r> FromRow<'r, PgRow> + Send + Unpin,
    {
        query.fetch_one(&mut *self.lock().await).await
    }
}

/// Run `f` with the org scope `scope` on `pool`, lending it the scoped connection.
///
/// The typed twin of [`with_org_request_scope`](crate::org_scope::with_org_request_scope), with
/// one difference: it never nests.
///
/// - No scope bound: it opens one exactly as the untyped entry does (one request-dedicated
///   connection, the fence variables bound at session level, reset on every exit).
/// - The same scope already bound on the same pool: it joins it. No second connection, no second
///   bind, no second scope frame.
/// - Any other scope bound: it refuses with [`ScopeError::NestedScope`] and does not run `f`.
///
/// # Errors
/// [`ScopeError::NestedScope`] as above; [`ScopeError::Database`] when acquiring the connection
/// or binding the fence fails.
pub async fn enter_org_scope<F, R>(pool: &PgPool, scope: OrgScope, f: F) -> Result<R, ScopeError>
where
    F: AsyncFnOnce(&ScopedConn) -> R,
{
    enter(pool, scope, None, f).await
}

/// [`enter_org_scope`] plus the request's audit attribution, the typed twin of
/// [`with_org_request_scope_and_audit`](crate::org_scope::with_org_request_scope_and_audit).
///
/// Joins an ambient scope only when both the scope and the attribution already bound are exactly
/// these; otherwise, with any scope bound, it refuses with [`ScopeError::NestedScope`].
///
/// # Errors
/// As [`enter_org_scope`].
pub async fn enter_org_scope_and_audit<F, R>(
    pool: &PgPool,
    scope: OrgScope,
    audit: RequestAuditContext,
    f: F,
) -> Result<R, ScopeError>
where
    F: AsyncFnOnce(&ScopedConn) -> R,
{
    enter(pool, scope, Some(audit), f).await
}

async fn enter<F, R>(
    pool: &PgPool,
    scope: OrgScope,
    audit: Option<RequestAuditContext>,
    f: F,
) -> Result<R, ScopeError>
where
    F: AsyncFnOnce(&ScopedConn) -> R,
{
    if let Some(holder) = ambient_holder() {
        // An entry without attribution joins whatever attribution the ambient scope carries; an
        // entry with attribution joins only when it is exactly the ambient one.
        let attribution_matches =
            audit.is_none() || audit == crate::audit_context::current_request_audit();
        if attribution_matches && crate::org_scope::ambient_org_scope_is(pool, &scope) {
            return Ok(f(&ScopedConn { holder }).await);
        }
        return Err(ScopeError::NestedScope);
    }
    // The opening path holds the connection, the bind statements and the scope's task-locals;
    // boxing keeps all of that off the caller's stack, as the untyped entry does.
    let opened = Box::pin(crate::org_scope::open_org_request_scope_with(
        pool,
        scope,
        audit.as_ref(),
        |holder| async move { f(&ScopedConn { holder }).await },
    ))
    .await?;
    Ok(opened)
}

/// Run `f` on the request scope already bound to this task, lending it the scoped connection.
///
/// This is how code below the composition edge (a handler body, a service the handler calls)
/// gets the typed handle without knowing which scope the edge entered.
///
/// # Errors
/// [`ScopeError::NotInScope`] when no request scope is bound.
pub async fn join_scope<F, R>(f: F) -> Result<R, ScopeError>
where
    F: AsyncFnOnce(&ScopedConn) -> R,
{
    let holder = ambient_holder().ok_or(ScopeError::NotInScope)?;
    Ok(f(&ScopedConn { holder }).await)
}

/// The connection the ambient request scope's statements run on: the active write transaction's
/// when one rides the request connection, else the request connection. `None` when no request
/// scope is bound, even if a write transaction holds a pool connection of its own: such a
/// connection carries only what the transaction bound, which is not a request scope.
fn ambient_holder() -> Option<Holder> {
    crate::company_scope::request_conn_only()?;
    crate::company_scope::current_request_conn()
}

/// The pool a module service holds instead of a `PgPool`.
///
/// It is deliberately not an sqlx executor and does not dereference to the pool, so a statement
/// cannot be pointed at the bare pool by accident (`query.execute(&self.pool)` does not compile).
/// Its statement methods ride the ambient request scope when one is bound and run plainly on the
/// pool otherwise: a module stays tenant-agnostic (ADR-0029), works unscoped in its own tests,
/// and is fenced by whatever scope the composing service entered.
///
/// Cloning is cheap: it clones the pool handle.
#[derive(Clone, Debug)]
pub struct ScopedPool {
    pool: PgPool,
}

impl From<PgPool> for ScopedPool {
    fn from(pool: PgPool) -> Self {
        Self::new(pool)
    }
}

impl ScopedPool {
    /// Wrap the pool a module service is constructed with.
    #[must_use]
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// The bare pool, for the few paths that must not ride a request scope: migrations, boot
    /// checks, and jobs that enter a scope of their own from the task's root.
    ///
    /// A statement run on it sees no fence variables; on a fenced table that means it sees no
    /// rows. The name is long on purpose, so every use is easy to find in review.
    #[must_use]
    pub fn unfenced_pool(&self) -> &PgPool {
        &self.pool
    }

    /// Run a write or DDL statement on the ambient scoped connection, or on the pool when no
    /// scope is bound.
    ///
    /// # Errors
    /// The statement's database error.
    pub async fn execute(
        &self,
        query: Query<'_, Postgres, PgArguments>,
    ) -> Result<PgQueryResult, sqlx::Error> {
        crate::org_scope::execute_scoped(&self.pool, query).await
    }

    /// Fetch every row of an untyped query, scoped as [`execute`](Self::execute) is.
    ///
    /// # Errors
    /// The statement's database error.
    pub async fn fetch_all(
        &self,
        query: Query<'_, Postgres, PgArguments>,
    ) -> Result<Vec<PgRow>, sqlx::Error> {
        crate::org_scope::fetch_all_rows_scoped(&self.pool, query).await
    }

    /// Fetch at most one row of an untyped query, scoped as [`execute`](Self::execute) is.
    ///
    /// # Errors
    /// The statement's database error.
    pub async fn fetch_optional(
        &self,
        query: Query<'_, Postgres, PgArguments>,
    ) -> Result<Option<PgRow>, sqlx::Error> {
        crate::org_scope::fetch_optional_row_scoped(&self.pool, query).await
    }

    /// Fetch exactly one row of an untyped query, scoped as [`execute`](Self::execute) is.
    ///
    /// # Errors
    /// The statement's database error.
    pub async fn fetch_one(
        &self,
        query: Query<'_, Postgres, PgArguments>,
    ) -> Result<PgRow, sqlx::Error> {
        crate::org_scope::fetch_one_row_scoped(&self.pool, query).await
    }

    /// A connection for any sqlx call (typed rows, scalars, several statements): the ambient
    /// scoped connection, locked, when a scope is bound; otherwise a connection acquired from the
    /// pool.
    ///
    /// Do not hold it across a call that runs other scoped statements: inside a scope they lock
    /// the same connection and would wait for it.
    ///
    /// # Errors
    /// [`ScopeError::OtherDatabase`] when the ambient org scope belongs to another pool;
    /// [`ScopeError::Database`] when acquiring a pool connection fails.
    pub async fn acquire(&self) -> Result<ScopedPoolConn, ScopeError> {
        if crate::org_scope::ambient_org_scope_on_other_pool(&self.pool) {
            return Err(ScopeError::OtherDatabase);
        }
        match ambient_holder() {
            Some(holder) => Ok(ScopedPoolConn(Lease::Scoped(holder.lock_owned().await))),
            None => Ok(ScopedPoolConn(Lease::Pooled(self.pool.acquire().await?))),
        }
    }

    /// Run `f` on the ambient request scope, lending it the scoped connection: for verbs that
    /// must not run unscoped, where the plain-pool fallback of the other methods would be wrong.
    ///
    /// # Errors
    /// [`ScopeError::NotInScope`] when no request scope is bound; [`ScopeError::OtherDatabase`]
    /// when the ambient org scope belongs to another pool.
    pub async fn scoped<F, R>(&self, f: F) -> Result<R, ScopeError>
    where
        F: AsyncFnOnce(&ScopedConn) -> R,
    {
        if crate::org_scope::ambient_org_scope_on_other_pool(&self.pool) {
            return Err(ScopeError::OtherDatabase);
        }
        join_scope(f).await
    }
}

/// A connection lent by [`ScopedPool::acquire`]. Dereferences to the Postgres connection.
pub struct ScopedPoolConn(Lease);

enum Lease {
    /// The ambient request connection, locked for the lease.
    Scoped(OwnedMutexGuard<PoolConnection<Postgres>>),
    /// A pool connection, for a task with no request scope.
    Pooled(PoolConnection<Postgres>),
}

impl ScopedPoolConn {
    /// Whether this lease rides a request scope (`false`: a plain pool connection).
    #[must_use]
    pub fn is_scoped(&self) -> bool {
        matches!(self.0, Lease::Scoped(_))
    }
}

impl Deref for ScopedPoolConn {
    type Target = PgConnection;
    fn deref(&self) -> &PgConnection {
        match &self.0 {
            Lease::Scoped(guard) => guard,
            Lease::Pooled(conn) => conn,
        }
    }
}

impl DerefMut for ScopedPoolConn {
    fn deref_mut(&mut self) -> &mut PgConnection {
        match &mut self.0 {
            Lease::Scoped(guard) => guard,
            Lease::Pooled(conn) => conn,
        }
    }
}

/// Compile-time proof that the typed entry points stay usable from an axum handler, whose
/// future must be `Send`. Never called.
#[allow(
    dead_code,
    reason = "compile-time Send check only; the body is never run"
)]
fn entry_futures_are_send(pool: &PgPool, scope: OrgScope, scoped: &ScopedPool) {
    fn assert_send<T: Send>(_: T) {}
    assert_send(enter_org_scope(
        pool,
        scope.clone(),
        async |conn: &ScopedConn| conn.execute(sqlx::query("SELECT 1")).await,
    ));
    assert_send(enter_org_scope_and_audit(
        pool,
        scope,
        RequestAuditContext::default(),
        async |conn: &ScopedConn| conn.fetch_optional(sqlx::query("SELECT 1")).await,
    ));
    assert_send(join_scope(async |conn: &ScopedConn| {
        conn.fetch_all(sqlx::query("SELECT 1")).await
    }));
    assert_send(
        scoped.scoped(async |conn: &ScopedConn| conn.fetch_one(sqlx::query("SELECT 1")).await),
    );
    assert_send(scoped.execute(sqlx::query("SELECT 1")));
    assert_send(scoped.acquire());
}
