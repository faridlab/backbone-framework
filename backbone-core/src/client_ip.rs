//! The caller's address for a public endpoint, as rate limits and visit logs key on it.
//!
//! A service behind a reverse proxy sees the proxy's address on the socket and the real caller in
//! `X-Forwarded-For`. That header is only as honest as whoever wrote it: a client can send its own,
//! so it is read only when the deployment says a trusted proxy sits in front, and then only its
//! last entry, which is the hop that proxy itself appended.

use axum::http::HeaderMap;

/// The name `caller_ip` answers when neither a trusted forwarded address nor a socket address is
/// known.
pub const UNKNOWN_CALLER: &str = "unknown";

/// The caller's address as a string key.
///
/// With `trusted_proxy` set, the last non-empty entry of the first `X-Forwarded-For` header wins
/// (entries are comma separated and trimmed). Otherwise, and when that header is absent, not text,
/// or ends in an empty entry, the socket address is used, and [`UNKNOWN_CALLER`] when there is
/// none. The result is a key, not a parsed address: it is never validated as an IP.
#[must_use]
pub fn caller_ip(headers: &HeaderMap, socket_ip: Option<&str>, trusted_proxy: bool) -> String {
    if trusted_proxy {
        let last_hop = headers
            .get("x-forwarded-for")
            .and_then(|value| value.to_str().ok())
            .and_then(|list| list.rsplit(',').next())
            .map(str::trim)
            .filter(|hop| !hop.is_empty());
        if let Some(hop) = last_hop {
            return hop.to_owned();
        }
    }
    socket_ip.unwrap_or(UNKNOWN_CALLER).to_owned()
}

#[cfg(test)]
#[path = "client_ip_tests.rs"]
mod tests;
