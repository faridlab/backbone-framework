//! Test harness for Backbone modules.
//!
//! A module test needs only `DATABASE_URL`. The harness builds a template database once from
//! the module's migrations (and those of the modules it depends on), then gives every test its
//! own clone of it with `CREATE DATABASE … TEMPLATE`. Tests are isolated from each other and
//! can run in parallel; no hand-prepared database and no shared rows.
//!
//! ```no_run
//! use backbone_testing::TestDb;
//!
//! static DB: TestDb = TestDb::new(&["migrations"]);
//!
//! #[tokio::test]
//! async fn writes_a_row() -> Result<(), Box<dyn std::error::Error>> {
//!     let db = DB.fresh().await?;
//!     sqlx::query("INSERT INTO tax.tax_category (name) VALUES ('VAT')")
//!         .execute(db.pool())
//!         .await?;
//!     Ok(())
//! }
//! ```
//!
//! The template is reused across runs while the migration files are unchanged, and rebuilt
//! (replacing the old one) when any of them changes.
#![forbid(unsafe_code)]

mod database;
mod error;
mod migrations;
#[cfg(feature = "org-scope")]
mod scope;

pub use database::{TestDatabase, TestDb};
pub use error::HarnessError;
#[cfg(feature = "org-scope")]
pub use scope::in_company_scope;
