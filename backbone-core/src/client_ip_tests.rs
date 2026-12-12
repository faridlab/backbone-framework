//! The trust rules `caller_ip` encodes: a forwarded address is believed only behind a trusted
//! proxy, and then only the hop that proxy appended.

use axum::http::{HeaderMap, HeaderValue};

use super::{caller_ip, UNKNOWN_CALLER};

fn forwarded(value: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        "x-forwarded-for",
        HeaderValue::from_str(value).expect("header value is ascii"),
    );
    headers
}

#[test]
fn an_untrusted_caller_cannot_choose_its_own_address() {
    let headers = forwarded("6.6.6.6");
    assert_eq!(caller_ip(&headers, Some("10.0.0.9"), false), "10.0.0.9");
}

#[test]
fn a_trusted_proxy_hands_over_the_last_hop_it_appended() {
    let headers = forwarded("6.6.6.6, 203.0.113.7");
    assert_eq!(caller_ip(&headers, Some("10.0.0.9"), true), "203.0.113.7");
}

#[test]
fn the_hop_is_trimmed() {
    let headers = forwarded("  203.0.113.7  ");
    assert_eq!(caller_ip(&headers, None, true), "203.0.113.7");
}

#[test]
fn a_trusted_proxy_without_the_header_falls_back_to_the_socket() {
    assert_eq!(
        caller_ip(&HeaderMap::new(), Some("10.0.0.9"), true),
        "10.0.0.9"
    );
}

#[test]
fn an_empty_last_entry_falls_back_to_the_socket() {
    let headers = forwarded("203.0.113.7,");
    assert_eq!(caller_ip(&headers, Some("10.0.0.9"), true), "10.0.0.9");
}

#[test]
fn a_header_that_is_not_text_falls_back_to_the_socket() {
    let mut headers = HeaderMap::new();
    headers.insert(
        "x-forwarded-for",
        HeaderValue::from_bytes(&[0xff, 0xfe]).expect("opaque bytes are a valid value"),
    );
    assert_eq!(caller_ip(&headers, Some("10.0.0.9"), true), "10.0.0.9");
}

#[test]
fn no_address_at_all_is_unknown() {
    assert_eq!(caller_ip(&HeaderMap::new(), None, false), UNKNOWN_CALLER);
    assert_eq!(caller_ip(&forwarded(""), None, true), UNKNOWN_CALLER);
}
