//! A check a host puts on its pool: a connection returns only when its last user left nothing on it.
//!
//! This crate ends its own transactions and clears its own scopes when their future is dropped. It
//! cannot do that for a transaction it did not open. `sqlx` 0.8 counts a transaction only once the
//! server has confirmed it, so a `pool.begin()` dropped while it waits for that answer (a client that
//! hangs up, a timeout) returns its connection with the transaction open and unknown to the driver.
//! The next write on it answers Ok and is never committed. `sqlx` fixed this in 0.9.1.
//!
//! The check is not on by default: it costs one round trip each time a connection returns, and it takes
//! the pool's single `after_release` hook, which is the host's to give.

use sqlx::postgres::PgPoolOptions;
use sqlx::{Executor, PgConnection, Row};

use crate::audit_context::AUDIT_CONTEXT_VARS;
use crate::org_scope::ORG_FENCE_VARS;

/// `options` with a check that closes a returned connection when a transaction is open on it, or when
/// a setting of a request scope, of its audit attribution or one of `host_settings` is left on it.
///
/// It replaces an `after_release` hook already set on `options`. Name a host setting only if it is empty
/// whenever no request uses it: one with a value of its own, from the role or the database, would close
/// every connection.
///
/// # Errors
/// `Configuration` when a host setting is not a name such as `app.user_id`. Postgres answers nothing for
/// a name it does not know, so the check would silently never look at it.
///
/// ```no_run
/// # async fn connect(url: &str) -> Result<sqlx::PgPool, sqlx::Error> {
/// use backbone_orm::{release_check::close_unclean, PgPoolOptions};
///
/// close_unclean(PgPoolOptions::new().max_connections(20), &["app.user_id"])?
///     .connect(url)
///     .await
/// # }
/// ```
pub fn close_unclean(
    options: PgPoolOptions,
    host_settings: &[&str],
) -> Result<PgPoolOptions, sqlx::Error> {
    if let Some(name) = host_settings.iter().find(|name| !is_setting_name(name)) {
        let refused =
            format!("`{name}` is not the name of a request setting, such as `app.user_id`");
        return Err(sqlx::Error::Configuration(refused.into()));
    }
    let look = look_sql(host_settings);
    Ok(options.after_release(move |conn, _| {
        let look = look.clone();
        Box::pin(async move { is_clean(conn, &look).await })
    }))
}

/// Whether Postgres accepts `name` for a setting of an application: identifiers joined by dots.
fn is_setting_name(name: &str) -> bool {
    let identifier = |part: &str| {
        !part.starts_with(|c: char| c.is_ascii_digit() || c == '$')
            && !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
    };
    name.contains('.') && name.split('.').all(identifier)
}

/// Two answers: is a transaction open, and is a setting left.
///
/// Sent as text without arguments, so as one simple query. Outside a transaction it starts its own, at
/// the very time of the statement; inside one, `now()` is still the time of the earlier `BEGIN`.
fn look_sql(host_settings: &[&str]) -> String {
    let settings: Vec<String> = ORG_FENCE_VARS
        .iter()
        .chain(&AUDIT_CONTEXT_VARS)
        .chain(host_settings)
        .map(|name| format!("current_setting('{name}', true)"))
        .collect();
    format!(
        "SELECT now() <> statement_timestamp(), concat({}) <> ''",
        settings.join(", ")
    )
}

/// An aborted transaction refuses the query; the error makes the pool close the connection too.
async fn is_clean(conn: &mut PgConnection, look: &str) -> Result<bool, sqlx::Error> {
    let row = conn.fetch_one(look).await?;
    let (open, scoped): (bool, bool) = (row.try_get(0)?, row.try_get(1)?);
    if open || scoped {
        tracing::warn!(
            target: "backbone_orm::release_check",
            open_transaction = open,
            request_settings = scoped,
            "closing a database connection its last user left unclean",
        );
    }
    Ok(!open && !scoped)
}
