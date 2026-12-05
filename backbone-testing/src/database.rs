//! The template database, built once from the migrations, and the per-test clones of it.

use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::{Connection, Executor, PgConnection, PgPool, Postgres, Transaction};
use tokio::sync::OnceCell;

use crate::migrations::{self, MigrationSet};
use crate::HarnessError;

/// Numbers the clones one test process makes, so their names never collide.
static CLONE_SEQ: AtomicU64 = AtomicU64::new(0);

/// Postgres refuses to clone a database while another session is connected to it.
const SOURCE_IN_USE: &str = "55006";

/// The test databases of one module: a template built once from the module's migrations, and
/// a fresh clone of it for every test.
///
/// Declare one per test binary as a `static`, listing the migration directories relative to the
/// crate's `Cargo.toml`. List the modules the migrations depend on first:
///
/// ```no_run
/// use backbone_testing::TestDb;
///
/// static DB: TestDb = TestDb::new(&["../backbone-accounting/migrations", "migrations"]);
///
/// # async fn example() -> Result<(), backbone_testing::HarnessError> {
/// let db = DB.fresh().await?; // an empty, fully migrated database owned by this test
/// sqlx::query("SELECT 1").execute(db.pool()).await?;
/// # Ok(()) }
/// ```
///
/// Only `DATABASE_URL` is needed: the database it names is used to create the others, so its
/// user needs the `CREATEDB` privilege.
pub struct TestDb {
    sources: &'static [&'static str],
    template: OnceCell<Template>,
}

/// A built template database.
struct Template {
    name: String,
    admin: PgConnectOptions,
}

impl TestDb {
    /// Declares the test databases built from `sources`, the migration directories in the order
    /// they run. Nothing touches the database until the first [`fresh`](Self::fresh).
    #[must_use]
    pub const fn new(sources: &'static [&'static str]) -> Self {
        Self {
            sources,
            template: OnceCell::const_new(),
        }
    }

    /// A new database for one test: a clone of the template, with every migration applied and
    /// no rows the test did not write. It is dropped when the returned value is dropped.
    ///
    /// The first call of a test process builds the template, or reuses the one an earlier run
    /// left while the migration files are unchanged. Tests can call this in parallel.
    ///
    /// # Errors
    ///
    /// A [`HarnessError`] when `DATABASE_URL` is missing, a migration fails, or Postgres refuses
    /// to create the database.
    pub async fn fresh(&self) -> Result<TestDatabase, HarnessError> {
        let template = self
            .template
            .get_or_try_init(|| build_template(self.sources))
            .await?;
        let name = clone_name();
        clone_template(&template.admin, &template.name, &name).await?;
        let options = template.admin.clone().database(&name);
        let pool = match PgPoolOptions::new()
            .max_connections(8)
            .connect_with(options)
            .await
        {
            Ok(pool) => pool,
            Err(err) => {
                drop_database(&template.admin, &name).await?;
                return Err(err.into());
            }
        };
        Ok(TestDatabase {
            pool,
            name,
            admin: template.admin.clone(),
        })
    }
}

/// One test's own database. Dropping it drops the database.
pub struct TestDatabase {
    pool: PgPool,
    name: String,
    admin: PgConnectOptions,
}

impl TestDatabase {
    /// A pool on this test's database, to hand to a module builder or to query directly.
    #[must_use]
    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    /// The database's name, useful when a failing test should be inspected by hand
    /// (set `BACKBONE_TEST_KEEP_DB=1` to keep the database of a test that panics).
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// A transaction that is rolled back when it is dropped without a commit, for a test that
    /// writes through one connection and wants nothing to survive even inside its own database.
    ///
    /// # Errors
    ///
    /// The database error when no connection could be taken from the pool.
    pub async fn begin(&self) -> Result<Transaction<'static, Postgres>, HarnessError> {
        Ok(self.pool.begin().await?)
    }
}

impl Drop for TestDatabase {
    fn drop(&mut self) {
        let name = std::mem::take(&mut self.name);
        if std::thread::panicking() && std::env::var_os("BACKBONE_TEST_KEEP_DB").is_some() {
            eprintln!("backbone-testing: kept the database of the failed test: {name}");
            return;
        }
        let admin = self.admin.clone();
        let drop_and_wait = move || drop_on_own_thread(admin, name);
        // `DROP DATABASE … WITH (FORCE)` waits until every backend of the server acknowledges it,
        // including one mid-handshake for another task of this test. On a multi-thread runtime,
        // `block_in_place` first hands this worker's other tasks to other workers, so that
        // handshake can finish while the drop waits; blocking the worker directly would stall
        // until Postgres gives up on the handshake.
        let on_multi_thread = tokio::runtime::Handle::try_current()
            .is_ok_and(|rt| rt.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread);
        if on_multi_thread {
            tokio::task::block_in_place(drop_and_wait);
        } else {
            drop_and_wait();
        }
    }
}

/// Drops `name` from a short-lived runtime on a thread of its own, and waits for it: Drop cannot
/// await, and the test's own runtime may already be shutting down. A failure is reported, and
/// the next run's sweep removes the database (see [`sweep_abandoned`]).
fn drop_on_own_thread(admin: PgConnectOptions, name: String) {
    let outcome = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|err| format!("{name}: {err}"))?;
        runtime
            .block_on(drop_database(&admin, &name))
            .map_err(|err| format!("{name}: {err}"))
    })
    .join();
    match outcome {
        Ok(Ok(())) => {}
        Ok(Err(reason)) => eprintln!("backbone-testing: could not drop test database {reason}"),
        Err(_) => eprintln!("backbone-testing: the thread dropping a test database panicked"),
    }
}

/// Test databases older than this are taken to be left behind by a finished process.
const ABANDONED_AFTER_SECS: u64 = 30 * 60;

/// Drops this crate's test databases that a finished process left behind: those of a run that
/// was killed or crashed, and those kept by `BACKBONE_TEST_KEEP_DB`. A clone's name
/// carries its creation time, so a database a running test still uses is never touched.
async fn sweep_abandoned(conn: &mut PgConnection) -> Result<(), HarnessError> {
    let prefix = clone_prefix();
    let names: Vec<String> =
        sqlx::query_scalar("SELECT datname FROM pg_database WHERE starts_with(datname, $1)")
            .bind(&prefix)
            .fetch_all(&mut *conn)
            .await?;
    let cutoff = unix_now().saturating_sub(ABANDONED_AFTER_SECS);
    for name in names {
        let created = name
            .get(prefix.len()..)
            .and_then(|rest| rest.split('_').next())
            .and_then(|secs| secs.parse::<u64>().ok());
        if created.is_some_and(|secs| secs < cutoff) {
            drop_database_on(conn, &name).await?;
        }
    }
    Ok(())
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The connection options `DATABASE_URL` names.
fn admin_options() -> Result<PgConnectOptions, HarnessError> {
    let url = std::env::var("DATABASE_URL").map_err(|_| HarnessError::MissingDatabaseUrl)?;
    PgConnectOptions::from_str(&url).map_err(HarnessError::InvalidDatabaseUrl)
}

/// Resolves `sources` against the crate under test, whose `Cargo.toml` directory cargo passes
/// to every test process.
fn resolve(sources: &[&str]) -> Vec<PathBuf> {
    let base = std::env::var_os("CARGO_MANIFEST_DIR").map_or_else(PathBuf::new, PathBuf::from);
    sources.iter().map(|s| base.join(Path::new(s))).collect()
}

/// A name for the template, unique per crate and migration content and within Postgres's
/// 63-byte identifier limit.
fn template_name(tag: &str, set: &MigrationSet) -> String {
    format!(
        "bbt_tpl_{tag}_{}",
        set.fingerprint.get(..12).unwrap_or(&set.fingerprint)
    )
}

/// Names one template lineage: the crate under test plus the list of migration directories.
/// Two test binaries of one crate that list different directories get separate templates, so
/// rebuilding one never removes the other.
fn set_tag(sources: &[&str]) -> String {
    format!(
        "{}_{:08x}",
        crate_tag(),
        fnv1a(&sources.join("\n")) & 0xffff_ffff
    )
}

/// FNV-1a: stable across runs and toolchains, unlike std's hasher.
fn fnv1a(text: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// The crate under test, as an identifier fragment (cargo sets `CARGO_PKG_NAME` for tests).
fn crate_tag() -> String {
    let name = std::env::var("CARGO_PKG_NAME").unwrap_or_else(|_| "crate".to_owned());
    name.trim_start_matches("backbone-")
        .chars()
        .take(24)
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect()
}

/// The start every clone name of this crate shares; the creation time follows it.
fn clone_prefix() -> String {
    format!("bbt_{}_", crate_tag())
}

/// `bbt_<crate>_<created unix secs>_<pid>_<sequence>`: unique on the server, and old enough to
/// sweep is readable from the name alone.
fn clone_name() -> String {
    let seq = CLONE_SEQ.fetch_add(1, Ordering::Relaxed);
    format!(
        "{}{}_{}_{}",
        clone_prefix(),
        unix_now(),
        std::process::id(),
        seq
    )
}

/// A stable advisory-lock key per template lineage, so only one process at a time builds or
/// replaces that lineage's template.
fn lock_key(tag: &str) -> i64 {
    i64::from_ne_bytes(fnv1a(&format!("backbone-testing:{tag}")).to_ne_bytes())
}

/// Builds the template for `sources` unless one with the same migration content exists.
async fn build_template(sources: &'static [&'static str]) -> Result<Template, HarnessError> {
    let admin = admin_options()?;
    let set = migrations::read(&resolve(sources))?;
    let tag = set_tag(sources);
    let name = template_name(&tag, &set);

    let mut conn = PgConnection::connect_with(&admin).await?;
    sqlx::query("SELECT pg_advisory_lock($1)")
        .bind(lock_key(&tag))
        .execute(&mut conn)
        .await?;
    let mut built = sweep_abandoned(&mut conn).await;
    if built.is_ok() {
        built = ensure_template(&mut conn, &admin, &set, &tag, &name).await;
    }
    // Closing the session releases the advisory lock as well.
    conn.close().await?;
    built?;
    Ok(Template { name, admin })
}

/// Runs under the crate's advisory lock.
async fn ensure_template(
    conn: &mut PgConnection,
    admin: &PgConnectOptions,
    set: &MigrationSet,
    tag: &str,
    name: &str,
) -> Result<(), HarnessError> {
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pg_database WHERE datname = $1)")
            .bind(name)
            .fetch_one(&mut *conn)
            .await?;
    if exists {
        return Ok(());
    }

    // Templates of this lineage built from older migrations are no longer reachable.
    let stale: Vec<String> = sqlx::query_scalar(
        "SELECT datname FROM pg_database WHERE datname LIKE $1 AND datname <> $2",
    )
    .bind(format!("bbt_tpl_{}\\_%", tag.replace('_', "\\_")))
    .bind(name)
    .fetch_all(&mut *conn)
    .await?;
    for old in stale {
        run_sql(
            &mut *conn,
            &format!("ALTER DATABASE {} WITH IS_TEMPLATE false", quote(&old)),
        )
        .await?;
        drop_database_on(conn, &old).await?;
    }

    // Build under a scratch name and rename at the end, so a half-built template is never cloned.
    let building = format!("bbt_build_{tag}");
    drop_database_on(conn, &building).await?;
    run_sql(&mut *conn, &format!("CREATE DATABASE {}", quote(&building))).await?;
    if let Err(err) = apply(admin, &building, set).await {
        drop_database_on(conn, &building).await?;
        return Err(err);
    }
    run_sql(
        &mut *conn,
        &format!(
            "ALTER DATABASE {} RENAME TO {}; ALTER DATABASE {} WITH IS_TEMPLATE true",
            quote(&building),
            quote(name),
            quote(name)
        ),
    )
    .await?;
    Ok(())
}

/// Applies every migration to `database`, one file at a time, on one connection.
async fn apply(
    admin: &PgConnectOptions,
    database: &str,
    set: &MigrationSet,
) -> Result<(), HarnessError> {
    let mut conn = PgConnection::connect_with(&admin.clone().database(database)).await?;
    for file in &set.files {
        if let Err(source) = run_sql(&mut conn, &file.sql).await {
            conn.close().await?;
            return Err(HarnessError::Migration {
                file: file.path.clone(),
                source,
            });
        }
    }
    conn.close().await?;
    Ok(())
}

/// `CREATE DATABASE name TEMPLATE template`, retried while Postgres reports the template busy:
/// a parallel test may be mid-clone, and the builder's last session may still be closing.
async fn clone_template(
    admin: &PgConnectOptions,
    template: &str,
    name: &str,
) -> Result<(), HarnessError> {
    let mut conn = PgConnection::connect_with(admin).await?;
    let sql = format!(
        "CREATE DATABASE {} TEMPLATE {}",
        quote(name),
        quote(template)
    );
    let mut attempts = 0;
    let outcome = loop {
        match run_sql(&mut conn, &sql).await {
            Ok(()) => break Ok(()),
            Err(err) if attempts < 100 && is_source_in_use(&err) => {
                attempts += 1;
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(err) => break Err(err.into()),
        }
    };
    conn.close().await?;
    outcome
}

fn is_source_in_use(err: &sqlx::Error) -> bool {
    err.as_database_error()
        .and_then(sqlx::error::DatabaseError::code)
        .is_some_and(|code| code == SOURCE_IN_USE)
}

async fn drop_database(admin: &PgConnectOptions, name: &str) -> Result<(), HarnessError> {
    let mut conn = PgConnection::connect_with(admin).await?;
    let dropped = drop_database_on(&mut conn, name).await;
    conn.close().await?;
    dropped
}

async fn drop_database_on(conn: &mut PgConnection, name: &str) -> Result<(), HarnessError> {
    run_sql(
        &mut *conn,
        &format!("DROP DATABASE IF EXISTS {} WITH (FORCE)", quote(name)),
    )
    .await?;
    Ok(())
}

/// Runs one or more statements with the simple query protocol (migration files hold many).
async fn run_sql(conn: &mut PgConnection, sql: &str) -> Result<(), sqlx::Error> {
    conn.execute(sqlx::raw_sql(sql)).await.map(|_| ())
}

/// Quotes an identifier. Every name here is built by this crate, but quoting keeps that safe
/// even if a crate name ever carries a character Postgres would read differently.
fn quote(ident: &str) -> String {
    format!("\"{}\"", ident.replace('"', "\"\""))
}
