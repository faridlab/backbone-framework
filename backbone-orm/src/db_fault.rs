//! Tells a database that cannot answer from a database that answered with a refusal.
//!
//! A request that fails because postgres is away (stopped, restarting, out of
//! connections) is a temporary condition the client should retry, so a service
//! answers it 503. A refusal from a live database (a constraint, a missing row,
//! a bad statement) is the caller's or the service's fault and is not an outage.
//! The decision is made from the driver's error type and SQLSTATE, never from
//! the error text. [`is_unique_violation`] names one such refusal, a duplicate key,
//! which write services map onto a conflict rather than a failure.

use crate::org_scope::OrgScopeError;

/// SQLSTATE classes and codes that mean "the server cannot take this request now":
/// class 08 (connection exception), 57P01 to 57P03 (admin shutdown, crash
/// shutdown, cannot connect now) and 53300 (too many connections).
#[must_use]
pub fn is_unavailable_state(code: &str) -> bool {
    code.starts_with("08") || matches!(code, "57P01" | "57P02" | "57P03" | "53300")
}

/// True when `error` means the database could not be reached or could not take
/// the request right now, so a retry may succeed.
#[must_use]
pub fn is_unavailable(error: &sqlx::Error) -> bool {
    match error {
        sqlx::Error::Io(_)
        | sqlx::Error::Tls(_)
        | sqlx::Error::PoolTimedOut
        | sqlx::Error::PoolClosed
        | sqlx::Error::WorkerCrashed => true,
        sqlx::Error::Database(db) => db.code().as_deref().is_some_and(is_unavailable_state),
        _ => false,
    }
}

/// True when any error in `error`'s chain is a database that could not answer.
///
/// A repository hands its caller an `anyhow::Error` that wraps the driver's error,
/// optionally under context, so the cause is found by walking the chain, never by
/// reading the message.
#[must_use]
pub fn is_unavailable_cause(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        // `OrgScopeError` keeps the driver error in a field, not as its `source()`.
        cause
            .downcast_ref::<sqlx::Error>()
            .or_else(|| match cause.downcast_ref::<OrgScopeError>() {
                Some(OrgScopeError::Database(inner)) => Some(inner),
                _ => None,
            })
            .is_some_and(is_unavailable)
    })
}

/// True when `error` is the database refusing a write because it would duplicate a unique key.
///
/// A write service turns this into a conflict answer (the row already exists) instead of an
/// internal error. It reads the driver's classification of the SQLSTATE, never the message text.
#[must_use]
pub fn is_unique_violation(error: &sqlx::Error) -> bool {
    error
        .as_database_error()
        .is_some_and(sqlx::error::DatabaseError::is_unique_violation)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::borrow::Cow;
    use std::fmt;

    /// A database refusal carrying only a SQLSTATE, as a server sends it.
    #[derive(Debug)]
    struct Refusal(&'static str);

    impl fmt::Display for Refusal {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "refusal {}", self.0)
        }
    }

    impl std::error::Error for Refusal {}

    impl sqlx::error::DatabaseError for Refusal {
        fn message(&self) -> &'static str {
            "refusal"
        }
        fn code(&self) -> Option<Cow<'_, str>> {
            Some(Cow::Borrowed(self.0))
        }
        fn as_error(&self) -> &(dyn std::error::Error + Send + Sync + 'static) {
            self
        }
        fn as_error_mut(&mut self) -> &mut (dyn std::error::Error + Send + Sync + 'static) {
            self
        }
        fn into_error(self: Box<Self>) -> Box<dyn std::error::Error + Send + Sync + 'static> {
            self
        }
        fn kind(&self) -> sqlx::error::ErrorKind {
            sqlx::error::ErrorKind::Other
        }
    }

    #[test]
    fn a_server_state_decides_a_database_error() {
        for code in ["08006", "57P01", "53300"] {
            assert!(
                is_unavailable(&sqlx::Error::Database(Box::new(Refusal(code)))),
                "{code}"
            );
        }
        for code in ["23505", "42P01"] {
            assert!(
                !is_unavailable(&sqlx::Error::Database(Box::new(Refusal(code)))),
                "{code}"
            );
        }
    }

    #[test]
    fn a_lost_connection_or_pool_is_unavailable() {
        let refused = std::io::Error::from(std::io::ErrorKind::ConnectionRefused);
        assert!(is_unavailable(&sqlx::Error::Io(refused)));
        assert!(is_unavailable(&sqlx::Error::Tls("handshake".into())));
        assert!(is_unavailable(&sqlx::Error::PoolTimedOut));
        assert!(is_unavailable(&sqlx::Error::PoolClosed));
        assert!(is_unavailable(&sqlx::Error::WorkerCrashed));
    }

    #[test]
    fn a_refusal_from_a_live_database_is_not() {
        assert!(!is_unavailable(&sqlx::Error::RowNotFound));
        assert!(!is_unavailable(&sqlx::Error::ColumnNotFound("x".into())));
        assert!(!is_unavailable(&sqlx::Error::Protocol("bad frame".into())));
    }

    #[test]
    fn the_shutdown_and_connection_states_are_unavailable() {
        for code in [
            "08000", "08006", "08001", "57P01", "57P02", "57P03", "53300",
        ] {
            assert!(is_unavailable_state(code), "{code}");
        }
        for code in [
            "23505", "42883", "42P01", "P0001", "40001", "53200", "57014",
        ] {
            assert!(!is_unavailable_state(code), "{code}");
        }
    }

    #[test]
    fn the_cause_is_found_through_anyhow_context() {
        let outage = anyhow::Error::from(sqlx::Error::PoolTimedOut).context("loading the order");
        assert!(is_unavailable_cause(&outage));
        let refusal = anyhow::Error::from(sqlx::Error::RowNotFound).context("loading the order");
        assert!(!is_unavailable_cause(&refusal));
        assert!(!is_unavailable_cause(&anyhow::anyhow!("pool timed out")));
        let scope = anyhow::Error::new(OrgScopeError::Database(sqlx::Error::PoolTimedOut));
        assert!(is_unavailable_cause(&scope));
        assert!(!is_unavailable_cause(&anyhow::Error::new(
            OrgScopeError::MissingSpineHelpers
        )));
    }

    /// A database refusal that reports a chosen kind, as the driver classifies a SQLSTATE.
    #[derive(Debug)]
    struct Classified(sqlx::error::ErrorKind);

    impl fmt::Display for Classified {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "classified refusal")
        }
    }

    impl std::error::Error for Classified {}

    impl sqlx::error::DatabaseError for Classified {
        fn message(&self) -> &'static str {
            "classified"
        }
        fn as_error(&self) -> &(dyn std::error::Error + Send + Sync + 'static) {
            self
        }
        fn as_error_mut(&mut self) -> &mut (dyn std::error::Error + Send + Sync + 'static) {
            self
        }
        fn into_error(self: Box<Self>) -> Box<dyn std::error::Error + Send + Sync + 'static> {
            self
        }
        fn kind(&self) -> sqlx::error::ErrorKind {
            match self.0 {
                sqlx::error::ErrorKind::UniqueViolation => sqlx::error::ErrorKind::UniqueViolation,
                sqlx::error::ErrorKind::ForeignKeyViolation => {
                    sqlx::error::ErrorKind::ForeignKeyViolation
                }
                _ => sqlx::error::ErrorKind::Other,
            }
        }
    }

    #[test]
    fn a_duplicate_key_is_a_unique_violation() {
        let duplicate = sqlx::Error::Database(Box::new(Classified(
            sqlx::error::ErrorKind::UniqueViolation,
        )));
        assert!(is_unique_violation(&duplicate));
    }

    #[test]
    fn other_refusals_and_non_database_errors_are_not_unique_violations() {
        let foreign_key = sqlx::Error::Database(Box::new(Classified(
            sqlx::error::ErrorKind::ForeignKeyViolation,
        )));
        assert!(!is_unique_violation(&foreign_key));
        assert!(!is_unique_violation(&sqlx::Error::Database(Box::new(
            Refusal("42P01")
        ))));
        assert!(!is_unique_violation(&sqlx::Error::RowNotFound));
        assert!(!is_unique_violation(&sqlx::Error::PoolTimedOut));
    }
}
