use super::enhanced_code;

#[test]
fn a_reply_that_starts_with_an_enhanced_code_gives_it() {
    for (reply, code) in [
        ("5.1.1 no such user", Some("5.1.1")),
        ("4.7.12 later", Some("4.7.12")),
        ("5.7.1", Some("5.7.1")),
        ("no such user 5.1.1", None),
        ("3.1.1 no such class", None),
        ("5.1 short", None),
        ("5.1.1.1 an address", None),
        ("5.1.x", None),
        ("5..1", None),
        ("", None),
    ] {
        assert_eq!(enhanced_code(reply).as_deref(), code, "{reply:?}");
    }
}
