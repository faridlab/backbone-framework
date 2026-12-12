//! `double_option` must keep three states apart; a patch endpoint's meaning rests on it.

use serde::Deserialize;

use super::double_option;

#[derive(Debug, Deserialize, PartialEq)]
#[allow(
    clippy::option_option,
    reason = "the three-state patch field is exactly what `double_option` exists to deserialize"
)]
struct Patch {
    #[serde(default, deserialize_with = "double_option")]
    note: Option<Option<String>>,
}

fn parse(json: &str) -> Result<Patch, serde_json::Error> {
    serde_json::from_str(json)
}

#[test]
fn a_missing_field_leaves_the_column_alone() {
    assert_eq!(parse("{}").expect("parses"), Patch { note: None });
}

#[test]
fn an_explicit_null_clears_the_column() {
    assert_eq!(
        parse(r#"{"note": null}"#).expect("parses"),
        Patch { note: Some(None) }
    );
}

#[test]
fn a_value_sets_the_column() {
    assert_eq!(
        parse(r#"{"note": "hi"}"#).expect("parses"),
        Patch {
            note: Some(Some("hi".to_owned()))
        }
    );
}

#[test]
fn a_value_of_the_wrong_type_is_an_error_not_a_silent_clear() {
    assert!(parse(r#"{"note": 5}"#).is_err());
}
