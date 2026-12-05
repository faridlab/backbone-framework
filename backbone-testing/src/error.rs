//! The one error type the harness returns.

use std::path::PathBuf;

/// Why a test database could not be prepared.
///
/// Every variant names what to fix, so a red test run caused by setup reads as setup and
/// never as a regression in the code under test.
#[derive(Debug, thiserror::Error)]
pub enum HarnessError {
    /// `DATABASE_URL` is not set.
    #[error(
        "DATABASE_URL is not set: point it at a Postgres server where this user may create databases, \
         for example postgres://postgres:postgres@127.0.0.1:5432/postgres"
    )]
    MissingDatabaseUrl,

    /// `DATABASE_URL` is set but is not a Postgres connection URL.
    #[error("DATABASE_URL is not a valid Postgres URL: {0}")]
    InvalidDatabaseUrl(#[source] sqlx::Error),

    /// A migration directory could not be listed or one of its files could not be read.
    #[error("could not read migrations at {path}: {source}")]
    ReadMigrations {
        /// The directory or file that failed.
        path: PathBuf,
        /// The underlying I/O error.
        #[source]
        source: std::io::Error,
    },

    /// The migration directories hold no `.up.sql` or plain `.sql` file at all, which almost
    /// always means a wrong path.
    #[error("no migration files found in {0:?}: check the paths given to TestDb::new")]
    NoMigrations(Vec<PathBuf>),

    /// A migration failed while the template database was being built.
    #[error("migration {file} failed while building the template database: {source}")]
    Migration {
        /// The migration file that failed.
        file: PathBuf,
        /// The error Postgres returned.
        #[source]
        source: sqlx::Error,
    },

    /// Any other database error: connecting, creating or cloning a database.
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
}
