//! Query parameter parser: converts HTTP query params into QueryFilter

use anyhow::Result;
use std::collections::HashMap;
use std::collections::HashSet;

use super::condition::FilterCondition;
use super::error::{QueryParamError, QueryParamReason};
use super::query::QueryFilter;
use super::types::{FilterLogical, FilterOperator, FilterValue, SortDirection, SortSpec};
use super::validation::{is_valid_field, sanitize_field_name};

/// The operator keywords a `field[operator]` filter accepts, as the refusal of an unknown one
/// lists them.
const OPERATOR_KEYWORDS: &str = "eq, ne, gt, gte, lt, lte, like, ilike, notlike, contain, \
     notcontain, startwith, endwith, in, notin, between, notbetween, isnull, isnotnull, or";

/// `name` as a field name, or the refusal of the parameter `parameter` that carries it.
fn field_of(name: &str, parameter: &str) -> Result<String> {
    sanitize_field_name(name).map_err(|_| {
        QueryParamError::new(
            parameter,
            QueryParamReason::InvalidFieldName,
            format!("`{parameter}` does not name a field: field names are letters, digits and underscores"),
        )
        .into()
    })
}

/// A paging value as a whole, non-negative number, or the refusal of its parameter.
fn count_of(parameter: &str, value: &str) -> Result<u32> {
    value
        .trim()
        .parse::<u32>()
        .map_err(|_| QueryParamError::not_a_number(parameter, value).into())
}

/// Built-in PostgreSQL types that should NOT have their values normalized.
/// Any column_type not in this list is treated as a custom enum type whose
/// values should be converted from PascalCase/camelCase to snake_case.
const BUILTIN_PG_TYPES: &[&str] = &[
    "uuid",
    "numeric",
    "decimal",
    "integer",
    "int",
    "int4",
    "int8",
    "bigint",
    "smallint",
    "int2",
    "real",
    "float",
    "float4",
    "float8",
    "double precision",
    "boolean",
    "bool",
    "text",
    "varchar",
    "char",
    "timestamp",
    "timestamptz",
    "date",
    "time",
    "timetz",
    "interval",
    "jsonb",
    "json",
    "bytea",
    "inet",
    "cidr",
    "macaddr",
];

/// Check if a column type is a custom enum (not a built-in PostgreSQL type)
pub(crate) fn is_custom_enum_type(col_type: &str) -> bool {
    !BUILTIN_PG_TYPES.contains(&col_type.to_lowercase().as_str())
}

/// Audit-metadata timestamp fields that live inside the `metadata` JSONB
/// column rather than as top-level columns. When a filter targets one of
/// these, the field is rewritten to `(metadata->>'<field>')::timestamptz`
/// so the generated SQL is valid PostgreSQL.
///
/// All entities in the schema-driven migrations follow this convention —
/// timestamps live in `metadata` to keep them out of the entity's typed
/// schema and let triggers manage them uniformly. Without this rewrite,
/// any client sending `?updated_at[gte]=...` (e.g. mobile delta-sync)
/// gets a `column "updated_at" does not exist` 500 error.
const AUDIT_METADATA_FIELDS: &[&str] = &["created_at", "updated_at", "deleted_at"];

/// If `field` is one of the audit-metadata timestamps, return the
/// SQL expression that reads it from the `metadata` JSONB column with
/// a timestamptz cast (so range comparisons work). Otherwise return
/// `None` and the caller should use the field name as-is.
pub(crate) fn audit_metadata_sql_expr(field: &str) -> Option<String> {
    if AUDIT_METADATA_FIELDS.contains(&field) {
        Some(format!("(metadata->>'{}')::timestamptz", field))
    } else {
        None
    }
}

/// Convert PascalCase or camelCase string to snake_case.
/// E.g., "Detergent" → "detergent", "StainRemover" → "stain_remover",
///       "DryCleanChemical" → "dry_clean_chemical"
pub(crate) fn to_snake_case(s: &str) -> String {
    let mut result = String::with_capacity(s.len() + 4);
    for (i, ch) in s.chars().enumerate() {
        if ch.is_uppercase() && i > 0 {
            result.push('_');
        }
        result.push(ch.to_lowercase().next().unwrap_or(ch));
    }
    result
}

/// Normalize a filter value for custom enum types (PascalCase → snake_case).
/// Handles both single and comma-separated values.
fn normalize_enum_value(value: String) -> String {
    if value.contains(',') {
        value
            .split(',')
            .map(|v| to_snake_case(v.trim()))
            .collect::<Vec<_>>()
            .join(",")
    } else {
        to_snake_case(&value)
    }
}

/// True for a key in the framework's internal `__` namespace (`__base_condition`,
/// `__base_condition[eq]`, …), which no client-supplied filter may use.
pub fn is_internal_key(key: &str) -> bool {
    key.trim_start().starts_with("__")
}

/// Parse filter from query parameters HashMap
///
/// # Arguments
///
/// * `params` - Query parameters from the HTTP request
/// * `column_types` - PostgreSQL enum type mappings for casting
/// * `allowed_fields` - Optional allow-list of valid field names for security
///
/// # Example Input
///
/// ```text
/// {
///     "username[contain]": "john",
///     "age[gt]": "18",
///     "status[eq]": "active",
///     "orderby[name]": "asc",
///     "search": "query"
/// }
/// ```
pub fn parse_filters(
    params: &HashMap<String, String>,
    column_types: &HashMap<String, String>,
    allowed_fields: Option<&HashSet<String>>,
) -> Result<QueryFilter> {
    let mut filter = QueryFilter::new();
    let mut or_conditions: Vec<FilterCondition> = Vec::new();

    for (key, value) in params {
        // `__`-prefixed keys are the framework's internal namespace, never a filter a client
        // may send. They are skipped like any other invalid key: in particular a client can
        // never supply raw SQL for the WHERE clause, which only repository code may add
        // (see `QueryFilter::add_base_condition`).
        if is_internal_key(key) {
            continue;
        }

        // Parse bracket notation: field[operator]
        if let Some(bracket_pos) = key.find('[') {
            if key.ends_with(']') {
                let field = &key[..bracket_pos];
                let sanitized_field = field_of(field, key)?;

                // Validate against allow-list if provided
                if let Some(allowed) = allowed_fields {
                    if !is_valid_field(&sanitized_field, allowed) {
                        continue; // Skip invalid fields
                    }
                }

                let operator_str = &key[bracket_pos + 1..key.len() - 1];

                // THE SORT BRACKET GRAMMAR: `orderby[column]=direction`. The
                // bracket grammar is `field[operator]`, so the key splits as
                // field="orderby", operator=column — the column rides the
                // OPERATOR slot. Recognize the sort prefix HERE, before the
                // operator match would look for an operator named after the
                // column and silently drop the sort (the wire's sorts have
                // been empty this whole time).
                if field.eq_ignore_ascii_case("orderby") || field.eq_ignore_ascii_case("sort") {
                    let sort_field = field_of(operator_str, key)?;
                    if let Some(allowed) = allowed_fields {
                        if !is_valid_field(&sort_field, allowed) {
                            continue;
                        }
                    }
                    // Direction: `desc`/`asc`, or a `-` prefix as the plain
                    // form allows; anything else is ascending.
                    let v = value.trim();
                    let (f, dir) = if let Some(stripped) = v.strip_prefix('-') {
                        (stripped, crate::filter::types::SortDirection::Desc)
                    } else if v.eq_ignore_ascii_case("desc") {
                        (
                            sort_field.as_str(),
                            crate::filter::types::SortDirection::Desc,
                        )
                    } else {
                        (
                            sort_field.as_str(),
                            crate::filter::types::SortDirection::Asc,
                        )
                    };
                    let _ = f;
                    filter.add_sort(SortSpec::new(sort_field, dir));
                    continue;
                }

                // Handle special operators
                match operator_str.to_ascii_lowercase().as_str() {
                    "orderby" => {
                        // orderby[field]=direction
                        let sort_field = audit_metadata_sql_expr(&sanitized_field)
                            .unwrap_or_else(|| sanitized_field.clone());
                        filter.add_sort(SortSpec::new(sort_field, SortDirection::from_str(value)));
                        continue;
                    }
                    "or" | "orwhere" => {
                        // Store OR conditions to process later. They compare like `eq`, so
                        // they take the same enum normalization and the same cast.
                        let or_value = match column_types.get(&sanitized_field) {
                            Some(col_type) if is_custom_enum_type(col_type) => {
                                normalize_enum_value(value.clone())
                            }
                            _ => value.clone(),
                        };
                        let condition = FilterCondition::new(
                            sanitized_field.clone(),
                            FilterOperator::Equal,
                            FilterValue::from_string(or_value, false),
                        )
                        .with_logical(FilterLogical::Or);
                        let condition = match column_types.get(&sanitized_field) {
                            Some(col_type) => condition.with_column_type(col_type.clone()),
                            None => condition,
                        };
                        or_conditions.push(condition);
                        continue;
                    }
                    _ => {
                        // Standard operator
                        if let Some(op) = FilterOperator::from_str(operator_str) {
                            // Normalize enum values (PascalCase → snake_case) for custom enum types
                            let filter_value =
                                if let Some(col_type) = column_types.get(&sanitized_field) {
                                    if is_custom_enum_type(col_type) {
                                        normalize_enum_value(value.clone())
                                    } else {
                                        value.clone()
                                    }
                                } else {
                                    value.clone()
                                };

                            // Audit timestamps live in `metadata` JSONB — rewrite the
                            // field to the SQL expression that reads from there.
                            let condition_field = audit_metadata_sql_expr(&sanitized_field)
                                .unwrap_or_else(|| sanitized_field.clone());

                            // In/NotIn carry a comma-separated list on the
                            // wire, and Between/NotBetween a `low,high` pair:
                            // split into the multi-value bind so each element
                            // takes its own cast placeholder. Between used to
                            // stay a single value, which bound no parameter
                            // for its two placeholders and failed every time.
                            let is_list = matches!(
                                op,
                                FilterOperator::In
                                    | FilterOperator::NotIn
                                    | FilterOperator::Between
                                    | FilterOperator::NotBetween
                            );
                            let condition = FilterCondition::new(
                                condition_field,
                                op.clone(),
                                FilterValue::from_string(filter_value, is_list),
                            );

                            // Add column type for casting. Audit-metadata fields need
                            // `::timestamptz` on the RHS too — the LHS expression casts the
                            // JSONB extract, but the bound parameter is still text and Postgres
                            // has no implicit `timestamptz <op> text` operator.
                            let condition = if audit_metadata_sql_expr(&sanitized_field).is_some() {
                                condition.with_column_type("timestamptz".to_string())
                            } else if let Some(col_type) = column_types.get(&sanitized_field) {
                                condition.with_column_type(col_type.clone())
                            } else {
                                condition
                            };

                            filter.add_condition(condition);
                        } else {
                            return Err(QueryParamError::new(
                                key.as_str(),
                                QueryParamReason::UnknownOperator,
                                format!(
                                    "`{key}`: `{operator_str}` is not a filter operator (use one of {OPERATOR_KEYWORDS})"
                                ),
                            )
                            .into());
                        }
                    }
                }
            } else {
                return Err(QueryParamError::new(
                    key.as_str(),
                    QueryParamReason::InvalidFieldName,
                    format!("`{key}` opens an operator bracket it never closes"),
                )
                .into());
            }
        } else {
            // Handle non-bracket keys (simple equality or special keys)
            match key.to_ascii_lowercase().as_str() {
                "orderby" | "sort" => {
                    // Simple orderby: orderby=field or orderby[field]=dir
                    if value.contains(',') {
                        // Multiple fields: orderby=name,-age
                        for part in value.split(',') {
                            let part = part.trim();
                            if part.is_empty() {
                                continue;
                            }
                            let direction = if part.starts_with('-') {
                                SortDirection::Desc
                            } else {
                                SortDirection::Asc
                            };
                            let field = part.trim_start_matches('-');
                            let sanitized = field_of(field, key)?;
                            let sort_field = audit_metadata_sql_expr(&sanitized)
                                .unwrap_or_else(|| sanitized.clone());
                            // Validate against allow-list if provided
                            if let Some(allowed) = allowed_fields {
                                if is_valid_field(&sanitized, allowed) {
                                    filter.add_sort(SortSpec::new(sort_field, direction));
                                }
                            } else {
                                filter.add_sort(SortSpec::new(sort_field, direction));
                            }
                        }
                    } else {
                        // One field, and it may carry the same `-` descending
                        // prefix the comma form does. Sanitizing the value
                        // WITH the prefix rejected it, so a single-field
                        // descending sort was silently dropped — the request
                        // answered unsorted and nothing said so.
                        // The value may carry a `:dir` suffix (the wire
                        // also speaks `orderby=field:desc`); split it off so
                        // the colon does not fail the field sanitizer and
                        // silently drop the sort.
                        let (bare, suffix_dir) = match value.split_once(':') {
                            Some((f, d)) => (
                                f,
                                if d.trim().eq_ignore_ascii_case("desc") {
                                    Some(SortDirection::Desc)
                                } else {
                                    Some(SortDirection::Asc)
                                },
                            ),
                            None => (value.as_str(), None),
                        };
                        let direction = match (bare.starts_with('-'), suffix_dir) {
                            (true, _) => SortDirection::Desc,
                            (false, Some(d)) => d,
                            (false, None) => SortDirection::Asc,
                        };
                        let field = bare.trim_start_matches('-');
                        if field.trim().is_empty() {
                            continue; // `orderby=` asks for no sort
                        }
                        let sanitized = field_of(field, key)?;
                        let sort_field = audit_metadata_sql_expr(&sanitized)
                            .unwrap_or_else(|| sanitized.clone());
                        if let Some(allowed) = allowed_fields {
                            if is_valid_field(&sanitized, allowed) {
                                filter.add_sort(SortSpec::new(sort_field, direction));
                            }
                        } else {
                            filter.add_sort(SortSpec::new(sort_field, direction));
                        }
                    }
                }
                "search" => {
                    filter.search = Some(value.clone());
                }
                "searchfields" => {
                    let mut columns = Vec::new();
                    for s in value.split(',') {
                        let trimmed = s.trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        let sanitized = field_of(trimmed, key)?;
                        if allowed_fields
                            .map_or(true, |allowed| is_valid_field(&sanitized, allowed))
                        {
                            columns.push(sanitized);
                        }
                    }
                    filter.search_fields = columns;
                }
                // An empty paging value (`?limit=`) asks for nothing; a present one that is
                // not a number is refused by name.
                "limit" if !value.trim().is_empty() => {
                    filter.limit = Some(count_of(key, value)?);
                }
                "offset" if !value.trim().is_empty() => {
                    filter.offset = Some(count_of(key, value)?);
                }
                "page" if !value.trim().is_empty() => {
                    filter.page = Some(count_of(key, value)?);
                }
                "pagesize" | "perpage" | "per_page" if !value.trim().is_empty() => {
                    filter.limit = Some(count_of(key, value)?);
                }
                "limit" | "offset" | "page" | "pagesize" | "perpage" | "per_page" => {}
                "after" => {
                    filter.cursor_after = Some(value.clone());
                }
                "before" => {
                    filter.cursor_before = Some(value.clone());
                }
                "estimate" | "estimate_total" => {
                    filter.estimate_total = matches!(value.as_str(), "1" | "true" | "yes");
                }
                _ => {
                    // Treat as simple equality filter
                    // Skip if it's a known non-filter parameter
                    if !matches!(key.as_str(), "fields" | "include" | "with") {
                        // Validate and sanitize the field name
                        let sanitized_field = field_of(key, key)?;

                        // Validate against allow-list if provided
                        if let Some(allowed) = allowed_fields {
                            if !is_valid_field(&sanitized_field, allowed) {
                                continue; // Skip invalid fields
                            }
                        }

                        // Normalize enum values (PascalCase → snake_case) for custom enum types
                        let filter_value =
                            if let Some(col_type) = column_types.get(&sanitized_field) {
                                if is_custom_enum_type(col_type) {
                                    normalize_enum_value(value.clone())
                                } else {
                                    value.clone()
                                }
                            } else {
                                value.clone()
                            };

                        // Audit timestamps live in `metadata` JSONB — rewrite the
                        // field to the SQL expression that reads from there.
                        let condition_field = audit_metadata_sql_expr(&sanitized_field)
                            .unwrap_or_else(|| sanitized_field.clone());

                        let condition = FilterCondition::new(
                            condition_field,
                            FilterOperator::Equal,
                            FilterValue::from_string(filter_value, value.contains(',')),
                        );

                        let condition = if audit_metadata_sql_expr(&sanitized_field).is_some() {
                            condition.with_column_type("timestamptz".to_string())
                        } else if let Some(col_type) = column_types.get(&sanitized_field) {
                            condition.with_column_type(col_type.clone())
                        } else {
                            condition
                        };

                        filter.add_condition(condition);
                    }
                }
            }
        }
    }

    // Add OR conditions at the end
    for condition in or_conditions {
        filter.add_condition(condition);
    }

    Ok(filter)
}

#[cfg(test)]
mod orderby_wire_tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn orderby_bracket_key_populates_sorts() {
        let mut params = HashMap::new();
        params.insert("orderby[employeeNumber]".to_string(), "desc".to_string());
        let f = parse_filters(&params, &HashMap::new(), None).unwrap();
        assert_eq!(f.sorts.len(), 1, "sorts: {:?}", f.sorts);
        assert_eq!(f.sorts[0].field, "employee_number");
        assert!(matches!(
            f.sorts[0].direction,
            crate::filter::types::SortDirection::Desc
        ));
    }

    #[test]
    fn orderby_plain_key_populates_sorts() {
        let mut params = HashMap::new();
        params.insert("orderby".to_string(), "employeeNumber:desc".to_string());
        let f = parse_filters(&params, &HashMap::new(), None).unwrap();
        assert!(!f.sorts.is_empty(), "sorts: {:?}", f.sorts);
    }
}
