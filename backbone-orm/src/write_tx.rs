//! The write transaction: one database transaction around everything a write does.
//!
//! A repository write commits on its own, statement by statement: a create commits, and only
//! then does the service run its after-hooks and publish its events. A crash between the two
//! loses the effect, and a hook that fails afterwards cannot undo the row. [`in_write_tx`] closes
//! that gap. It opens one transaction, publishes it as a task-local, and commits it only when the
//! whole write succeeds; every repository write path and every scoped statement helper then runs
//! on it instead of committing by itself.
//!
//! Behaviour without a write transaction is exactly what it was: a hand-written caller that
//! never opens one sees no change.
//!
//! # Which connection
//!
//! - When a request scope holds a dedicated connection
//!   ([`with_request_scope`](crate::company_scope::with_request_scope) or the org request scope),
//!   the transaction is begun on that connection. The fence variables it carries (company, org
//!   units, acting unit, audit attribution) were set at session level, so they hold inside the
//!   transaction without being set again, and ID-only lookups stay fenced.
//! - Otherwise a pool connection is taken, the transaction is begun, and the company scope of
//!   the task, the org scope and the audit attribution are bound transaction-locally, as
//!   [`bind_current_company`](crate::company_scope::bind_current_company) does for a bulk write.
//!
//! Row-level security therefore decides inside the transaction exactly what it decided outside.
//! A row it refuses refuses the write and, since Postgres aborts the transaction, the whole of it.
//!
//! # Nesting and savepoints
//!
//! A write transaction opened while one is already active joins it as a savepoint: if the inner
//! work fails, only the inner work is undone and the outer transaction can carry on; if the inner
//! work succeeds, its effects wait for the outer commit. The bulk repository paths use the same
//! mechanism, so a bulk write that fails inside a service's transaction rolls back its own rows
//! and reports the error without poisoning anything the caller already holds.
//!
//! Writes opened side by side (a `join!`) share one connection, so they take turns: each waits until
//! the one before it has ended, and only for those opened in the same write as itself, never for the
//! one it is nested in. A write that has started must therefore be polled to its end, or dropped, before
//! another opens beside it. One that is parked keeps its turn: a `select!` by reference whose other
//! branch goes on, a stream or `FuturesUnordered` that is no longer read, a future kept in a struct, or
//! two writes that wait for each other through a channel. The next write is refused after 30 seconds.
//!
//! The same refusal can meet code that runs one write after the other: a write dropped while its
//! statement still waits on the server, for a row lock say, keeps its turn until the server answers. Set
//! a `lock_timeout` below 30 seconds, so the server gives up first.
//!
//! A single statement, reads included, run beside an open nested write does not wait for it: on the
//! server it becomes part of that write. If that write is then undone, the statement is undone with it although it
//! answered `Ok`, so the outermost write is rolled back and answers an error. A request's statement run
//! outside any write, beside an open write of the same request, has no write to refuse: it is lost
//! silently when that write is undone. Do not run the two side by side.
//!
//! # Cancellation
//!
//! If the future running inside [`in_write_tx`] is dropped (a client disconnect, a timeout layer),
//! the rollback is queued on the connection before anyone else can use it, and the server runs it
//! ahead of the next statement. A transaction never returns to the pool open. An error its last
//! statement still answers is read and dropped with it, so the next statement never gets it.
//!
//! The same holds for a write nested in another as a savepoint: dropped alone (a timeout around it),
//! only its own work is undone and the outer write carries on. Two cases cannot be undone alone: a
//! nested write dropped while its savepoint is being released, and one whose drop meets another user of
//! the connection. The outer write is then rolled back and answers an error, never `Ok`. So a step cut
//! while its own inner write is beginning or ending refuses the whole outer write.
//!
//! # Reading through it
//!
//! While a write transaction is active, [`request_conn`](crate::company_scope) answers with its
//! connection, so every scoped read and write helper of this crate, and every repository method,
//! sees the transaction's own uncommitted rows. Code that opens a connection of its own (a bare
//! `pool.begin()` inside a hook) does not, and cannot see them: that is the one behaviour a hook
//! has to know about.

use std::future::Future;
use std::ops::{Deref, DerefMut};
use std::sync::{Arc, Mutex as SyncMutex, OnceLock, PoisonError};
use std::time::Duration;

use sqlx::pool::PoolConnection;
use sqlx::postgres::PgConnectOptions;
use sqlx::{Connection, Database, Executor, PgConnection, PgPool, Postgres, TransactionManager};
use tokio::sync::{Mutex, MutexGuard, OwnedMutexGuard};

type Tm = <Postgres as Database>::TransactionManager;
type Holder = Arc<Mutex<PoolConnection<Postgres>>>;
/// Held by the one write that is open among those that may not be open together.
pub(crate) type Turns = Arc<Mutex<()>>;

/// Shared by a transaction and every savepoint in it.
#[derive(Default)]
struct Shared {
    /// Why the transaction can no longer be kept, once it cannot.
    refused: OnceLock<&'static str>,
    /// Statements that ran in a write nested in their own: the depth of their write, and the depth they
    /// are at now.
    beside: SyncMutex<Vec<(usize, usize)>>,
    /// Present while a task undoes dropped units and holds the connection for that.
    undo: SyncMutex<Option<Undo>>,
}

struct Undo {
    /// The depth to go back to: the lowest one of the units dropped so far.
    base: usize,
    /// The turns of those units.
    turns: Vec<OwnedMutexGuard<()>>,
}

impl Shared {
    fn refuse(&self, reason: &'static str) {
        // The first reason is the one that counts.
        let _ = self.refused.set(reason);
    }

    fn beside(&self) -> std::sync::MutexGuard<'_, Vec<(usize, usize)>> {
        self.beside.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A statement of the write at depth `own` is about to run at depth `at`.
    fn ran(&self, own: usize, at: usize) {
        let mut beside = self.beside();
        if at > own && !beside.contains(&(own, at)) {
            beside.push((own, at));
        }
    }

    /// The unit begun at depth `base` was kept: what ran in it is now in the one around it.
    fn kept(&self, base: usize) {
        let mut beside = self.beside();
        for (_, at) in beside.iter_mut() {
            *at = base.min(*at);
        }
        beside.retain(|(own, at)| at > own);
    }

    /// The unit begun at depth `base` was undone, with every statement that ran in it.
    fn undone(&self, base: usize) {
        let mut beside = self.beside();
        if beside.iter().any(|&(own, at)| own <= base && at > base) {
            self.refuse(UNDONE_BESIDE);
        }
        beside.retain(|&(_, at)| at <= base);
    }

    fn undo(&self) -> std::sync::MutexGuard<'_, Option<Undo>> {
        self.undo.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Undo what [`Shared::undo`] names, and whatever is added to it meanwhile.
    async fn run_undo(&self, mut conn: OwnedMutexGuard<PoolConnection<Postgres>>) {
        let mut base = usize::MAX;
        loop {
            {
                let mut undo = self.undo();
                match undo.as_ref() {
                    Some(more) if more.base < base => base = more.base,
                    _ => {
                        // Before the lock goes, so a unit dropped next finds the connection free; and
                        // before the turns, so the next write does.
                        drop(conn);
                        undo.take();
                        return;
                    }
                }
            }
            rollback_to(&mut conn, base).await;
        }
    }
}

/// How long a write waits for its turn, and after how long it says so in the log.
const TURN_LIMIT: Duration = Duration::from_secs(30);
const TURN_WARNING: Duration = Duration::from_secs(5);

/// What a write answers when it worked but its transaction cannot be kept.
const NOT_WHOLE: &str =
    "the write transaction was rolled back: a write nested in it was dropped or \
                         refused in a way that could not be undone alone";

const UNDONE_BESIDE: &str =
    "the write transaction was rolled back: a statement of it ran while a write nested in it was open, \
     and was undone with that write";

/// What a write answers when its transaction had failed before its end.
const FAILED_BEFORE: &str =
    "the write was rolled back: a statement in it failed, and its error was ignored or came after the \
     statement had been dropped";

tokio::task_local! {
    /// The write transaction of the current task, published by [`in_write_tx`].
    static WRITE_TX: Arc<WriteTx>;
}

/// The write transaction of the current task: a handle to the connection it runs on.
///
/// Cloning the `Arc` is cheap; the connection is behind a mutex, so statements of one task run
/// one at a time, in order. After the transaction ends a clone that is still alive runs
/// statements outside any transaction, unscoped on a pool connection (fail-closed) or under the
/// request scope's own variables.
pub struct WriteTx {
    conn: Arc<Mutex<PoolConnection<Postgres>>>,
    /// The pool the transaction took its own connection from; `None` when it rides the request
    /// connection. A write transaction opened for another pool (a database per tenant) must not
    /// join this one.
    owned_pool: Option<Arc<PgConnectOptions>>,
    shared: Arc<Shared>,
    /// The turns of the writes nested directly in this one.
    nested: Turns,
    /// The transaction depth its own statements run at.
    depth: usize,
}

impl WriteTx {
    /// Begin the outermost transaction, with the scope of the task on it.
    async fn open(pool: &PgPool) -> Result<(Self, TxUnit), sqlx::Error> {
        let request = crate::company_scope::request_conn_only();
        let (conn, owned_pool, turns) = if let Some(request) = request {
            // The request's own connection: session-level fence variables already hold on it.
            (request.conn, None, request.turns)
        } else {
            let conn = Arc::new(Mutex::new(pool.acquire().await?));
            (conn, Some(pool.connect_options()), Turns::default())
        };
        let shared = Arc::new(Shared::default());
        let unit = TxUnit::begin_on(conn.clone(), shared.clone(), &turns).await?;
        if owned_pool.is_some() {
            // A transaction on a connection of its own carries nothing of the request: bind the
            // scope of the task onto it, transaction-locally, so the fence and the audit actor hold.
            // An error here drops the unit, which rolls it back.
            bind_task_scope(&mut *unit.conn().await).await?;
        }
        let tx = Self {
            conn,
            owned_pool,
            shared,
            nested: Turns::default(),
            depth: unit.base_depth + 1,
        };
        Ok((tx, unit))
    }

    /// Begin a savepoint of this transaction, once the one before it has ended.
    async fn nest(&self) -> Result<(Self, TxUnit), sqlx::Error> {
        let unit = self.begin_unit().await?;
        let tx = Self {
            conn: self.conn.clone(),
            owned_pool: self.owned_pool.clone(),
            shared: self.shared.clone(),
            nested: Turns::default(),
            depth: unit.base_depth + 1,
        };
        Ok((tx, unit))
    }

    async fn begin_unit(&self) -> Result<TxUnit, sqlx::Error> {
        TxUnit::begin_on(self.conn.clone(), self.shared.clone(), &self.nested).await
    }

    /// Lock the transaction's connection to run statements on it: `query.execute(&mut *tx.conn().await)`.
    ///
    /// Do not hold the guard across a call that runs repository methods or opens a savepoint:
    /// they lock the same connection and would wait for it.
    pub async fn conn(&self) -> WriteTxConn<'_> {
        WriteTxConn(lock_for_statement(&self.conn).await)
    }

    fn accepts(&self, pool: &PgPool) -> bool {
        match &self.owned_pool {
            None => true,
            Some(own) => Arc::ptr_eq(own, &pool.connect_options()),
        }
    }
}

/// The connection of a write transaction, locked. Dereferences to the Postgres connection.
pub struct WriteTxConn<'a>(MutexGuard<'a, PoolConnection<Postgres>>);

impl Deref for WriteTxConn<'_> {
    type Target = PgConnection;
    fn deref(&self) -> &PgConnection {
        &self.0
    }
}

impl DerefMut for WriteTxConn<'_> {
    fn deref_mut(&mut self) -> &mut PgConnection {
        &mut self.0
    }
}

/// The write transaction of the current task, if [`in_write_tx`] opened one.
pub fn current_write_tx() -> Option<Arc<WriteTx>> {
    WRITE_TX.try_with(|tx| tx.clone()).ok()
}

/// Whether the current task runs inside a write transaction.
pub fn in_write_tx_scope() -> bool {
    WRITE_TX.try_with(|_| ()).is_ok()
}

/// The connection of the active write transaction, for the scoped statement helpers.
pub(crate) fn current_conn() -> Option<Arc<Mutex<PoolConnection<Postgres>>>> {
    WRITE_TX.try_with(|tx| tx.conn.clone()).ok()
}

/// Lock `holder` for a statement of the current task. If a write nested in the task's own is open on it,
/// the statement runs in that one, which is noted.
pub(crate) async fn lock_for_statement(
    holder: &Mutex<PoolConnection<Postgres>>,
) -> MutexGuard<'_, PoolConnection<Postgres>> {
    let conn = holder.lock().await;
    let _ = WRITE_TX.try_with(|tx| {
        if std::ptr::eq(Arc::as_ptr(&tx.conn), holder) {
            tx.shared.ran(tx.depth, Tm::get_transaction_depth(&conn));
        }
    });
    conn
}

/// Wait until no other write is open beside the one that asks.
async fn take_turn(turns: &Turns) -> Result<OwnedMutexGuard<()>, sqlx::Error> {
    if let Ok(turn) = turns.clone().try_lock_owned() {
        return Ok(turn);
    }
    let mut turn = std::pin::pin!(turns.clone().lock_owned());
    if let Ok(turn) = tokio::time::timeout(TURN_WARNING, &mut turn).await {
        return Ok(turn);
    }
    tracing::warn!(
        target: "backbone_orm::write_tx",
        "a write has waited {} s for another write opened beside it",
        TURN_WARNING.as_secs(),
    );
    let rest = TURN_LIMIT.saturating_sub(TURN_WARNING);
    tokio::time::timeout(rest, turn).await.map_err(|_| {
        sqlx::Error::Protocol(format!(
            "waited {} s for another write opened beside this one; is it still being polled, or was it \
             dropped while its statement still waits on the server (set a lock_timeout)?",
            TURN_LIMIT.as_secs()
        ))
    })
}

/// Run `f` inside one transaction: committed when `f` returns `Ok`, rolled back when it returns
/// `Err` or is dropped.
///
/// Every repository write and scoped statement `f` runs, in this crate or in a hand-written
/// service that uses its helpers, rides the transaction (see the [module](self) docs). Opened
/// inside another write transaction for the same pool it is a savepoint of it.
///
/// # Errors
/// `f`'s own error; or a database error from beginning, binding the scope or committing, converted
/// through `E: From<sqlx::Error>`; or an error when another write opened beside it, in the same write or
/// request, has not ended after 30 seconds. A failed commit (a deferred constraint, a serialization
/// failure) is returned as an error and nothing of the transaction survives.
pub async fn in_write_tx<F, T, E>(pool: &PgPool, f: F) -> Result<T, E>
where
    F: Future<Output = Result<T, E>>,
    E: From<sqlx::Error>,
{
    let (tx, unit) = match current_write_tx().filter(|tx| tx.accepts(pool)) {
        Some(around) => around.nest().await?,
        None => WriteTx::open(pool).await?,
    };
    let result = WRITE_TX.scope(Arc::new(tx), f).await;
    unit.finish(result).await
}

/// Why a write transaction run through [`in_write_tx_result`] failed: the work's own error, or
/// the database while beginning, binding the scope or committing.
#[derive(Debug)]
pub enum WriteTxFailure<E> {
    /// The work returned this error; the transaction was rolled back.
    Inner(E),
    /// The database refused to begin, bind the scope or commit.
    Db(sqlx::Error),
}

impl<E> From<sqlx::Error> for WriteTxFailure<E> {
    fn from(e: sqlx::Error) -> Self {
        Self::Db(e)
    }
}

/// [`in_write_tx`] for work whose error type cannot absorb a `sqlx::Error`: the two kinds of
/// failure stay apart in [`WriteTxFailure`], so a caller maps each as it must.
pub async fn in_write_tx_result<F, T, E>(pool: &PgPool, f: F) -> Result<T, WriteTxFailure<E>>
where
    F: Future<Output = Result<T, E>>,
{
    in_write_tx(pool, async { f.await.map_err(WriteTxFailure::Inner) }).await
}

/// Bind the company or org scope of the current task, and its audit attribution, onto a
/// connection that is inside a transaction.
async fn bind_task_scope(conn: &mut PgConnection) -> Result<(), sqlx::Error> {
    match crate::org_scope::current_org_scope() {
        Some(scope) => crate::org_scope::bind_org_scope_on(conn, &scope).await,
        None => crate::company_scope::bind_current_company(conn).await,
    }
}

/// Run `f` as a savepoint of the active write transaction, so that a failure inside it, which
/// Postgres would otherwise let abort the whole transaction, is undone on its own and can be
/// handled. Outside a write transaction `f` simply runs.
///
/// For a probe that is allowed to fail: a lookup that tries one table spelling and then another,
/// or a count whose failure means "cannot tell".
pub(crate) async fn within_savepoint<T, F>(f: F) -> Result<T, sqlx::Error>
where
    F: Future<Output = Result<T, sqlx::Error>>,
{
    let Some(around) = current_write_tx() else {
        return f.await;
    };
    let (tx, unit) = around.nest().await?;
    let result = WRITE_TX.scope(Arc::new(tx), f).await;
    unit.finish(result).await
}

/// One transactional unit of a bulk write: begun here, finished with [`TxUnit::finish`].
///
/// Joins the active write transaction as a savepoint; otherwise begins a transaction on the
/// request connection when one is bound, which carries the request's whole fence (company, org
/// units, audit attribution); otherwise on a pool connection with the current company bound.
/// Every id-list and row-list batch begins here, so none of them sees less than a single write.
pub(crate) async fn begin_unit(pool: &PgPool) -> Result<TxUnit, sqlx::Error> {
    if let Some(around) = current_write_tx() {
        return around.begin_unit().await;
    }
    let shared = Arc::new(Shared::default());
    if let Some(request) = crate::company_scope::request_conn_only() {
        return TxUnit::begin_on(request.conn, shared, &request.turns).await;
    }
    let conn = Arc::new(Mutex::new(pool.acquire().await?));
    let unit = TxUnit::begin_on(conn, shared, &Turns::default()).await?;
    let bound = {
        let mut conn = unit.conn().await;
        crate::company_scope::bind_current_company(&mut conn).await
    };
    match bound {
        Ok(()) => Ok(unit),
        Err(e) => match unit.finish::<(), sqlx::Error>(Err(e)).await {
            Err(e) => Err(e),
            // `finish` rolls back and hands an error back unchanged; it never turns one into a
            // success. Should it ever, the unit is already finished and cannot be returned.
            Ok(()) => Err(sqlx::Error::Protocol(
                "rolling back after a failed company binding reported success".to_string(),
            )),
        },
    }
}

/// A begun transaction or savepoint on a held connection. Finish it with [`finish`](Self::finish):
/// dropping it unfinished rolls it back, as cancellation requires.
pub(crate) struct TxUnit {
    holder: Holder,
    /// The transaction depth before this unit began; the unit's own rollback returns to it.
    base_depth: usize,
    shared: Arc<Shared>,
    /// A savepoint on its way out: once the server has released it, it cannot be undone alone.
    releasing: bool,
    done: bool,
    /// Until this goes, no other write opens beside this one.
    turn: Option<OwnedMutexGuard<()>>,
}

impl TxUnit {
    async fn begin_on(
        holder: Holder,
        shared: Arc<Shared>,
        turns: &Turns,
    ) -> Result<Self, sqlx::Error> {
        let turn = take_turn(turns).await?;
        let conn = holder.clone().lock_owned().await;
        let base_depth = Tm::get_transaction_depth(&conn);
        begin(conn, base_depth, shared.clone()).await?;
        Ok(Self {
            holder,
            base_depth,
            shared,
            releasing: false,
            done: false,
            turn: Some(turn),
        })
    }

    /// The unit's connection, locked for one statement or one short run of them.
    pub(crate) async fn conn(&self) -> WriteTxConn<'_> {
        WriteTxConn(self.holder.lock().await)
    }

    /// Commit on `Ok`, roll back on `Err`, and return `result` (a failed commit replaces an `Ok`).
    pub(crate) async fn finish<T, E>(mut self, result: Result<T, E>) -> Result<T, E>
    where
        E: From<sqlx::Error>,
    {
        // `done` is set last: dropped while it still commits, the unit has to roll back.
        let holder = self.holder.clone();
        let mut conn = holder.lock().await;
        self.releasing = self.base_depth > 0 && result.is_ok();
        let finished = self.end(&mut conn, result).await;
        if finished.is_ok() {
            self.shared.kept(self.base_depth);
        } else {
            self.shared.undone(self.base_depth);
        }
        self.done = true;
        finished
    }

    async fn end<T, E>(
        &self,
        conn: &mut PoolConnection<Postgres>,
        result: Result<T, E>,
    ) -> Result<T, E>
    where
        E: From<sqlx::Error>,
    {
        match result {
            Ok(value) => {
                // Below the unit's own depth its transaction is gone, and there is nothing to commit.
                let whole = Tm::get_transaction_depth(conn) > self.base_depth;
                let refused = self.shared.refused.get().filter(|_| self.base_depth == 0);
                if !whole || refused.is_some() {
                    rollback_to(conn, self.base_depth).await;
                    let reason = refused.copied().unwrap_or(NOT_WHOLE);
                    return Err(sqlx::Error::Protocol(reason.to_string()).into());
                }
                // Postgres answers COMMIT on an aborted transaction with a quiet ROLLBACK, so a
                // statement that failed and whose error a hook swallowed would otherwise read as
                // a committed write. Only the outermost unit needs the probe: releasing a
                // savepoint of an aborted transaction is refused on its own.
                if self.base_depth == 0 {
                    if let Err(e) = sqlx::query("SELECT 1").execute(&mut **conn).await {
                        rollback_to(conn, self.base_depth).await;
                        return Err(name_failed_before(e).into());
                    }
                }
                match Tm::commit(conn).await {
                    Ok(()) => Ok(value),
                    Err(e) => {
                        // A failed COMMIT has already ended the transaction on the server; bring
                        // the driver's own depth back in line, or close the connection if it
                        // cannot.
                        rollback_to(conn, self.base_depth).await;
                        Err(name_failed_before(e).into())
                    }
                }
            }
            Err(e) => {
                rollback_to(conn, self.base_depth).await;
                Err(e)
            }
        }
    }
}

/// Postgres only says that the transaction "is aborted"; say how that comes about.
fn name_failed_before(e: sqlx::Error) -> sqlx::Error {
    let aborted = e
        .as_database_error()
        .is_some_and(|e| e.code().as_deref() == Some("25P02"));
    if aborted {
        sqlx::Error::Protocol(FAILED_BEFORE.to_string())
    } else {
        e
    }
}

/// Begins a transaction, or a savepoint at a `base` depth above 0, in a task of its own, which ends
/// even when the caller is dropped.
///
/// Dropped while it waits for the server, the driver would leave a `BEGIN` open without knowing of it,
/// and for a savepoint it would roll back the transaction around it; whoever writes on would lose their
/// work or save it outside any transaction. The task holds the connection until the server has answered,
/// and hands it to the caller or undoes it before anyone else gets the connection.
async fn begin(
    conn: OwnedMutexGuard<PoolConnection<Postgres>>,
    base: usize,
    shared: Arc<Shared>,
) -> Result<(), sqlx::Error> {
    let begun = tokio::spawn(async move {
        let mut begun = UndoIfDropped {
            conn,
            base,
            armed: true,
        };
        // The answers to earlier statements that nobody waits for any more are not this one's.
        let late = settle(&mut begun.conn).await;
        match Tm::begin(&mut begun.conn, None).await {
            Ok(()) => Ok(begun),
            Err(e) => {
                if base == 0 || !refuse_further_work(&mut begun.conn).await {
                    shared.refuse(NOT_WHOLE);
                    begun.conn.close_on_drop();
                }
                // A savepoint is refused because of the statement that failed late, if one did.
                Err(late.filter(|_| base > 0).unwrap_or(e))
            }
        }
    });
    let mut begun = begun.await.map_err(|e| {
        sqlx::Error::Protocol(format!("the task that begins it ended early: {e}"))
    })??;
    begun.armed = false;
    Ok(())
}

/// The driver answers a refused savepoint by rolling back the unit it was opened in, whose further work
/// would then land in whatever is around that unit. Open the unit again in the state it was in: failed,
/// refusing every statement until its own rollback. Answers whether that worked.
async fn refuse_further_work(conn: &mut PoolConnection<Postgres>) -> bool {
    // Any error fails it; this one needs no right and says in the server's log what it is for.
    let fail = "RELEASE SAVEPOINT refuse_work_after_a_failed_statement";
    Tm::begin(conn, None).await.is_ok() && conn.execute(fail).await.is_err()
}

/// A begun transaction or savepoint not yet handed to its unit; undone when nobody takes it.
struct UndoIfDropped {
    conn: OwnedMutexGuard<PoolConnection<Postgres>>,
    base: usize,
    armed: bool,
}

impl Drop for UndoIfDropped {
    fn drop(&mut self) {
        if self.armed {
            queue_rollback_to(&mut self.conn, self.base);
        }
    }
}

impl Drop for TxUnit {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        if self.releasing {
            self.shared.refuse(NOT_WHOLE);
        }
        let base = self.base_depth;
        self.shared.undone(base);
        let mut undo = self.shared.undo();
        if let Some(undo) = undo.as_mut() {
            // A unit nested in this one was dropped with it and is being undone: go on to this one.
            undo.base = undo.base.min(base);
            undo.turns.extend(self.turn.take());
            return;
        }
        // Queued here and now, so it runs before whatever the connection is used for next: the rest of
        // the write around this one, or the clearing of the request's scope.
        let conn = self.holder.clone().try_lock_owned().ok().map(|mut conn| {
            queue_rollback_to(&mut conn, base);
            conn
        });
        // Someone else is using the connection right now. A savepoint undone after them would take
        // their work with it unseen, so the transaction around it must not be kept.
        if conn.is_none() && base > 0 {
            self.shared.refuse(NOT_WHOLE);
        }
        // Without a runtime the process is ending, and the connection with it.
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let turn = self.turn.take();
        if let Some(conn) = conn {
            let turns = turn.into_iter().collect();
            *undo = Some(Undo { base, turns });
            let shared = self.shared.clone();
            runtime.spawn(async move { shared.run_undo(conn).await });
        } else {
            let holder = self.holder.clone();
            runtime.spawn(async move {
                rollback_to(&mut *holder.lock().await, base).await;
                drop(turn);
            });
        }
    }
}

/// Queue the rollback to `base` depth; the server gets it ahead of the connection's next statement.
fn queue_rollback_to(conn: &mut PoolConnection<Postgres>, base: usize) {
    while Tm::get_transaction_depth(conn) > base {
        Tm::start_rollback(conn);
    }
}

/// Roll back until the connection is at `base` depth; close the connection if that fails.
///
/// A statement dropped before its answer came may still answer an error, which the driver would hand to
/// the connection's next statement. It is read and dropped here. Nothing is hidden by that: should the
/// rollback itself be refused, the server goes on refusing the transaction, its commit included.
pub(crate) async fn rollback_to(conn: &mut PoolConnection<Postgres>, base: usize) {
    queue_rollback_to(conn, base);
    settle(conn).await;
}

/// Sends what is queued and reads every answer still to come; no round trip when there is none. Closes
/// the connection when that fails, and returns the first error a statement answered.
async fn settle(conn: &mut PoolConnection<Postgres>) -> Option<sqlx::Error> {
    let mut late = None;
    while let Err(e) = conn.flush().await {
        if e.as_database_error().is_none() {
            tracing::error!(
                target: "backbone_orm::write_tx",
                error = %e,
                "the connection of a write transaction failed; closing it instead of returning it to \
                 the pool",
            );
            conn.close_on_drop();
            break;
        }
        tracing::debug!(
            target: "backbone_orm::write_tx",
            error = %e,
            "a statement nobody waits for any more failed",
        );
        late.get_or_insert(e);
    }
    late
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_write_transaction_outside_a_scope() {
        assert!(current_write_tx().is_none());
        assert!(!in_write_tx_scope());
        assert!(current_conn().is_none());
    }

    /// A transaction on a connection of its own carries the request's actor, so the audit triggers
    /// of every row it writes name who made the change, and the actor dies with the transaction.
    #[tokio::test]
    async fn a_transaction_on_its_own_connection_carries_the_ambient_audit_actor() {
        let Ok(dsn) = std::env::var("BACKBONE_ORM_RLS_DSN") else {
            eprintln!("skipping: BACKBONE_ORM_RLS_DSN not set");
            return;
        };
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .connect(&dsn)
            .await
            .unwrap();
        let audit = crate::audit_context::RequestAuditContext::new("tx-actor");
        let actor_inside: Result<String, sqlx::Error> =
            crate::audit_context::with_request_audit(audit, async {
                in_write_tx(&pool, async {
                    let tx = current_write_tx().expect("a write transaction is active");
                    let mut conn = tx.conn().await;
                    sqlx::query_scalar("SELECT coalesce(current_setting('app.actor', true), '')")
                        .fetch_one(&mut *conn)
                        .await
                })
                .await
            })
            .await;
        assert_eq!(actor_inside.unwrap(), "tx-actor");
        let actor_after: String =
            sqlx::query_scalar("SELECT coalesce(current_setting('app.actor', true), '')")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            actor_after, "",
            "the actor must not ride the pooled connection into the next request"
        );
    }
}
