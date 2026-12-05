# backbone-testing

Test harness for Backbone modules: every test gets its own Postgres database, and only
`DATABASE_URL` has to be set.

The first test of a run builds a template database from the module's migrations (and those of
the modules it depends on, listed first). Every test then gets its own clone of it
(`CREATE DATABASE … TEMPLATE`), so tests are isolated, can run in parallel, and pass the same
way on every rerun. The template is reused while the migration files are unchanged and rebuilt
when one changes. A test's database is dropped when the test ends.

```rust
use backbone_testing::{in_company_scope, TestDb};

static DB: TestDb = TestDb::new(&["migrations"]);

#[tokio::test]
async fn records_a_tax_line() -> Result<(), Box<dyn std::error::Error>> {
    let db = DB.fresh().await?;
    let company = uuid::Uuid::new_v4();
    in_company_scope(db.pool(), company, async {
        // module code that reads and writes through the ambient org scope
    })
    .await?;
    Ok(())
}
```

- `DATABASE_URL` names any database on the server; its user needs `CREATEDB`.
- `TestDatabase::begin` gives a transaction that rolls back when dropped without a commit.
- `BACKBONE_TEST_KEEP_DB=1` keeps the database of a test that panics, for inspection; it is
  removed by a later run after 30 minutes, along with any database a killed run left behind.
- Feature `org-scope` (default) provides `in_company_scope`, which binds the same single-company
  scope a composing service binds per request.
