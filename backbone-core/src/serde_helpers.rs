//! Serde helpers for request bodies that must tell "absent" from "null".

use serde::{Deserialize, Deserializer};

/// Deserialize a field into `Option<Option<T>>` so a partial update can say three different things:
///
/// | In the body | Result | Meaning |
/// |---|---|---|
/// | field missing | `None` | leave the column alone |
/// | `"field": null` | `Some(None)` | clear the column |
/// | `"field": value` | `Some(Some(value))` | set the column |
///
/// Pair it with `#[serde(default)]`, which is what turns a missing field into `None`:
///
/// ```ignore
/// #[derive(Deserialize)]
/// struct Patch {
///     #[serde(default, deserialize_with = "backbone_core::serde_helpers::double_option")]
///     note: Option<Option<String>>,
/// }
/// ```
///
/// # Errors
///
/// Returns the deserializer's error when the field is present but is not a `T` or `null`.
pub fn double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

#[cfg(test)]
#[path = "serde_helpers_tests.rs"]
mod tests;
