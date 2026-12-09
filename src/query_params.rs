//! Query-string parsing into [`RawQueryParams`].
//!
//! This module decodes the query string and groups the supported parameters. It performs no
//! allowlist validation; that is the builder's job.

use std::collections::BTreeMap;

use crate::error::QueryBuilderError;

/// The supported top-level parameter names.
const FILTER_PREFIX: &str = "filter[";
const FIELDS_PREFIX: &str = "fields[";
const PAGE_PREFIX: &str = "page[";
const KNOWN_PREFIXES: &[&str] = &["filter[", "sort[", "include[", "fields["];

/// The requested page, before the builder applies defaults and limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PageRequest {
    /// `page[number]`, already validated as a positive integer.
    pub number: Option<usize>,
    /// `page[size]`, already validated as a positive integer; `max_page_size` is the builder's job.
    pub size: Option<usize>,
}

/// The raw, unvalidated contents of a query string.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RawQueryParams {
    /// `filter[name]` values, in the order each name first appeared. `None` is the root filter
    /// (rejected by validation, but represented so the builder can report it precisely).
    pub filters: BTreeMap<String, Vec<String>>,
    /// `sort` entries, in the order received.
    pub sorts: Vec<String>,
    /// `include` entries, in the order received.
    pub includes: Vec<String>,
    /// `fields[resource]` (or `None` for the root resource) entries, in order received.
    pub fields: BTreeMap<Option<String>, Vec<String>>,
    /// `page[number]` and `page[size]`; `None` when neither was sent.
    pub page: Option<PageRequest>,
}

impl RawQueryParams {
    /// Parses a raw query string.
    ///
    /// Decoding follows `application/x-www-form-urlencoded` rules (`+` becomes a space and `%XX`
    /// is decoded as UTF-8 bytes). Unknown top-level parameters are ignored. Malformed uses of the
    /// supported parameters return [`QueryBuilderError::MalformedQuery`].
    pub fn parse(input: &str) -> Result<Self, QueryBuilderError> {
        let mut params = Self::default();
        let input = input.strip_prefix('?').unwrap_or(input);
        if input.is_empty() {
            return Ok(params);
        }
        for (key, value) in form_urlencoded::parse(input.as_bytes()) {
            params.ingest_pair(key.as_ref(), value.as_ref())?;
        }
        Ok(params)
    }

    /// Builds params from already-decoded key/value pairs.
    ///
    /// This is the ergonomic entry point for framework extractors that expose query params as a map
    /// or iterator.
    pub fn from_pairs<I, K, V>(pairs: I) -> Result<Self, QueryBuilderError>
    where
        I: IntoIterator<Item = (K, V)>,
        K: AsRef<str>,
        V: AsRef<str>,
    {
        let mut params = Self::default();
        for (key, value) in pairs {
            params.ingest_pair(key.as_ref(), value.as_ref())?;
        }
        Ok(params)
    }

    fn ingest_pair(&mut self, key: &str, value: &str) -> Result<(), QueryBuilderError> {
        if key == "filter" {
            return Err(QueryBuilderError::MalformedQuery(
                "filter must use bracket notation, e.g. filter[name]=value".into(),
            ));
        }
        if key == "sort" {
            push_list(&mut self.sorts, value, "sort")?;
            return Ok(());
        }
        if key == "include" {
            push_list(&mut self.includes, value, "include")?;
            return Ok(());
        }
        if key == "fields" {
            let values = parse_list(value, "fields")?;
            self.fields.entry(None).or_default().extend(values);
            return Ok(());
        }

        if let Some(name) = parse_bracket_key(key, FILTER_PREFIX, "filter")? {
            let values = parse_list(value, &format!("filter[{name}]"))?;
            self.filters.entry(name).or_default().extend(values);
            return Ok(());
        }
        if let Some(name) = parse_bracket_key(key, FIELDS_PREFIX, "fields")? {
            let values = parse_list(value, &format!("fields[{name}]"))?;
            self.fields.entry(Some(name)).or_default().extend(values);
            return Ok(());
        }
        if key == "page" {
            return Err(QueryBuilderError::MalformedQuery(
                "page must use bracket notation, e.g. page[number]=2".into(),
            ));
        }
        if let Some(name) = parse_bracket_key(key, PAGE_PREFIX, "page")? {
            let is_number = match name.as_str() {
                "number" => true,
                "size" => false,
                _ => {
                    return Err(QueryBuilderError::MalformedQuery(format!(
                        "`page[{name}]` is not a valid pagination parameter"
                    )));
                }
            };
            let parsed = parse_page_value(&name, value)?;
            let page = self.page.get_or_insert_with(PageRequest::default);
            let slot = if is_number {
                &mut page.number
            } else {
                &mut page.size
            };
            if slot.replace(parsed).is_some() {
                return Err(QueryBuilderError::MalformedQuery(format!(
                    "`page[{name}]` must not be repeated"
                )));
            }
            return Ok(());
        }

        if is_malformed_known_key(key) {
            return Err(QueryBuilderError::MalformedQuery(format!(
                "`{key}` is not a valid parameter"
            )));
        }

        // Unknown top-level parameters are ignored (RF-02.6).
        Ok(())
    }
}

fn parse_bracket_key(
    key: &str,
    prefix: &str,
    kind: &str,
) -> Result<Option<String>, QueryBuilderError> {
    if !key.starts_with(prefix) {
        return Ok(None);
    }
    if !key.ends_with(']') {
        return Err(QueryBuilderError::MalformedQuery(format!(
            "`{key}` is missing a closing bracket"
        )));
    }
    let inner = &key[prefix.len()..key.len() - 1];
    if inner.is_empty() {
        return Err(QueryBuilderError::MalformedQuery(format!(
            "{kind}[] has an empty key"
        )));
    }
    if inner.contains('[') || inner.contains(']') {
        return Err(QueryBuilderError::MalformedQuery(format!(
            "`{key}` uses nested brackets"
        )));
    }
    Ok(Some(inner.to_string()))
}

fn is_malformed_known_key(key: &str) -> bool {
    KNOWN_PREFIXES.iter().any(|prefix| key.starts_with(prefix))
        || key.starts_with("sort[")
        || key.starts_with("include[")
}

fn parse_page_value(name: &str, value: &str) -> Result<usize, QueryBuilderError> {
    let value = value.trim();
    match value.parse::<usize>() {
        Ok(parsed) if parsed > 0 => Ok(parsed),
        _ => Err(QueryBuilderError::InvalidPaginationValue {
            parameter: format!("page[{name}]"),
            value: value.to_owned(),
            reason: "must be a positive integer".into(),
        }),
    }
}

fn parse_list(value: &str, name: &str) -> Result<Vec<String>, QueryBuilderError> {
    let values: Vec<String> = value
        .split(',')
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .map(str::to_owned)
        .collect();
    if values.is_empty() {
        return Err(QueryBuilderError::MalformedQuery(format!(
            "`{name}` must not be empty"
        )));
    }
    Ok(values)
}

fn push_list(target: &mut Vec<String>, value: &str, name: &str) -> Result<(), QueryBuilderError> {
    let values = parse_list(value, name)?;
    target.extend(values);
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;
    use crate::error::QueryBuilderError;

    fn parse(input: &str) -> RawQueryParams {
        RawQueryParams::parse(input).unwrap()
    }

    fn parse_err(input: &str) -> QueryBuilderError {
        RawQueryParams::parse(input).unwrap_err()
    }

    // RF-01.1
    #[test]
    fn parses_a_single_filter_value() {
        let params = parse("filter[status]=active");
        assert_eq!(
            params.filters.get("status").unwrap(),
            &["active".to_string()]
        );
    }

    // RF-01.2
    #[test]
    fn parses_comma_separated_filter_values_in_order() {
        let params = parse("filter[status]=active,pending");
        assert_eq!(
            params.filters.get("status").unwrap(),
            &["active".to_string(), "pending".to_string()]
        );
    }

    // RF-01.3
    #[test]
    fn preserves_nested_filter_keys() {
        let params = parse("filter[user.role]=admin");
        assert_eq!(
            params.filters.get("user.role").unwrap(),
            &["admin".to_string()]
        );
    }

    // RF-01.4
    #[test]
    fn parses_sorts_in_order() {
        let params = parse("sort=name,-created_at");
        assert_eq!(params.sorts, ["name", "-created_at"]);
    }

    #[test]
    fn absent_sort_is_empty() {
        let params = parse("filter[status]=active");
        assert!(params.sorts.is_empty());
    }

    // RF-01.6
    #[test]
    fn parses_includes_as_dotted_paths() {
        let params = parse("include=roles,posts.comments");
        assert_eq!(params.includes, ["roles", "posts.comments"]);
    }

    // RF-01.7
    #[test]
    fn parses_fields_for_a_resource_and_the_root() {
        let params = parse("fields[posts]=id,title&fields=id,name");
        assert_eq!(
            params.fields.get(&Some("posts".to_string())).unwrap(),
            &["id".to_string(), "title".to_string()]
        );
        assert_eq!(
            params.fields.get(&None).unwrap(),
            &["id".to_string(), "name".to_string()]
        );
    }

    // RF-01.8 malformed
    #[test]
    fn rejects_filter_without_brackets() {
        let err = parse_err("filter=status");
        assert!(matches!(err, QueryBuilderError::MalformedQuery(_)));
    }

    #[test]
    fn rejects_empty_filter_key() {
        let err = parse_err("filter[]=x");
        assert!(matches!(err, QueryBuilderError::MalformedQuery(_)));
    }

    #[test]
    fn rejects_nested_filter_brackets() {
        let err = parse_err("filter[a][b]=x");
        assert!(matches!(err, QueryBuilderError::MalformedQuery(_)));
    }

    #[test]
    fn rejects_malformed_filter_brackets() {
        let err = parse_err("filter[a=x");
        assert!(matches!(err, QueryBuilderError::MalformedQuery(_)));
    }

    #[test]
    fn rejects_empty_filter_value_list() {
        let err = parse_err("filter[status]=");
        assert!(matches!(err, QueryBuilderError::MalformedQuery(_)));
    }

    #[test]
    fn rejects_empty_sort_list() {
        let err = parse_err("sort=");
        assert!(matches!(err, QueryBuilderError::MalformedQuery(_)));
    }

    #[test]
    fn rejects_empty_include_list() {
        let err = parse_err("include=");
        assert!(matches!(err, QueryBuilderError::MalformedQuery(_)));
    }

    #[test]
    fn rejects_empty_fields_list() {
        let err = parse_err("fields[posts]=");
        assert!(matches!(err, QueryBuilderError::MalformedQuery(_)));
    }

    #[test]
    fn ignores_unknown_top_level_parameters() {
        let params = parse("limit=10&offset=5&filter[status]=active&unknown=1");
        assert_eq!(
            params.filters.get("status").unwrap(),
            &["active".to_string()]
        );
        assert!(params.sorts.is_empty());
    }

    #[test]
    fn malformed_input_never_panics_on_non_ascii() {
        let inputs = [
            "filter[státus]=activé",
            "sort=名字,-日期",
            "include=相关文章,コメント",
            "fields[文章]=编号,标题",
            "filter[broken=x",
            "%%%not=a&query",
        ];
        for input in inputs {
            let _ = RawQueryParams::parse(input);
        }
    }

    // T2.3 / D-7 form decoding
    #[test]
    fn decodes_form_urlencoded_values() {
        let params = parse("filter[name]=hello+world%21&sort=first+name");
        assert_eq!(
            params.filters.get("name").unwrap(),
            &["hello world!".to_string()]
        );
        assert_eq!(params.sorts, ["first name"]);
    }

    #[test]
    fn trims_tokens_and_discards_empty_commas() {
        let params =
            parse("filter[status]=active,%20pending%20,,&include=roles,%20posts.comments%20");
        assert_eq!(
            params.filters.get("status").unwrap(),
            &["active".to_string(), "pending".to_string()]
        );
        assert_eq!(params.includes, ["roles", "posts.comments"]);
    }

    // D-8 repeated keys accumulate
    #[test]
    fn repeated_keys_accumulate_in_order() {
        let params = parse(
            "include=roles&include=posts.comments&filter[status]=active&filter[status]=pending",
        );
        assert_eq!(params.includes, ["roles", "posts.comments"]);
        assert_eq!(
            params.filters.get("status").unwrap(),
            &["active".to_string(), "pending".to_string()]
        );
    }

    #[test]
    fn repeated_fields_accumulate_in_order() {
        let params = parse("fields[posts]=id&fields[posts]=title");
        assert_eq!(
            params.fields.get(&Some("posts".to_string())).unwrap(),
            &["id".to_string(), "title".to_string()]
        );
    }

    #[test]
    fn rejects_brackets_on_sort_and_include() {
        assert!(matches!(
            parse_err("sort[name]=asc"),
            QueryBuilderError::MalformedQuery(_)
        ));
        assert!(matches!(
            parse_err("include[posts]=1"),
            QueryBuilderError::MalformedQuery(_)
        ));
    }

    #[test]
    fn empty_input_produces_empty_params() {
        let params = parse("");
        assert!(params.filters.is_empty());
        assert!(params.sorts.is_empty());
        assert!(params.includes.is_empty());
        assert!(params.fields.is_empty());
    }

    #[test]
    fn from_pairs_supports_framework_style_maps() {
        let params = RawQueryParams::from_pairs([
            ("filter[status]", "active,pending"),
            ("sort", "-created_at"),
            ("include", "posts.comments"),
            ("fields[posts]", "id,title"),
            ("page[number]", "2"),
        ])
        .unwrap();
        assert_eq!(
            params.filters.get("status").unwrap(),
            &["active".to_string(), "pending".to_string()]
        );
        assert_eq!(params.sorts, ["-created_at"]);
        assert_eq!(params.includes, ["posts.comments"]);
        assert_eq!(
            params.fields.get(&Some("posts".to_string())).unwrap(),
            &["id".to_string(), "title".to_string()]
        );
    }

    #[test]
    fn parses_page_number_and_size() {
        let params = parse("page[number]=2&page[size]=15");
        assert_eq!(
            params.page,
            Some(PageRequest {
                number: Some(2),
                size: Some(15),
            })
        );
    }

    #[test]
    fn parses_page_number_and_size_independently() {
        assert_eq!(
            parse("page[number]=3").page,
            Some(PageRequest {
                number: Some(3),
                size: None,
            })
        );
        assert_eq!(
            parse("page[size]=25").page,
            Some(PageRequest {
                number: None,
                size: Some(25),
            })
        );
        assert_eq!(parse("").page, None);
    }

    #[test]
    fn rejects_pagination_without_brackets() {
        assert!(matches!(
            parse_err("page=1"),
            QueryBuilderError::MalformedQuery(_)
        ));
    }

    #[test]
    fn rejects_unknown_pagination_keys() {
        assert!(matches!(
            parse_err("page[foo]=1"),
            QueryBuilderError::MalformedQuery(_)
        ));
        assert!(matches!(
            parse_err("page[]=1"),
            QueryBuilderError::MalformedQuery(_)
        ));
        assert!(matches!(
            parse_err("page[a][b]=1"),
            QueryBuilderError::MalformedQuery(_)
        ));
    }

    #[test]
    fn rejects_unknown_pagination_keys_with_non_numeric_values() {
        assert!(matches!(
            parse_err("page[foo]=abc"),
            QueryBuilderError::MalformedQuery(_)
        ));
    }

    #[test]
    fn rejects_repeated_pagination_keys() {
        assert!(matches!(
            parse_err("page[number]=1&page[number]=2"),
            QueryBuilderError::MalformedQuery(_)
        ));
        assert!(matches!(
            parse_err("page[size]=1&page[size]=2"),
            QueryBuilderError::MalformedQuery(_)
        ));
    }

    #[test]
    fn rejects_non_positive_or_non_numeric_page_values() {
        for input in [
            "page[number]=0",
            "page[number]=-1",
            "page[number]=abc",
            "page[number]=",
            "page[size]=0",
            "page[size]=-1",
            "page[size]=abc",
            "page[size]=",
        ] {
            assert!(
                matches!(
                    parse_err(input),
                    QueryBuilderError::InvalidPaginationValue { .. }
                ),
                "expected InvalidPaginationValue for {input}"
            );
        }
    }

    #[test]
    fn parse_accepts_leading_question_mark() {
        let params = parse("?filter[status]=active&sort=-id");
        assert_eq!(
            params.filters.get("status").unwrap(),
            &["active".to_string()]
        );
        assert_eq!(params.sorts, ["-id"]);
    }
}
