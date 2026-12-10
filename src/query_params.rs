//! Query-string parsing into [`RawQueryParams`].
//!
//! This module decodes the query string and groups the supported parameters. It performs no
//! allowlist validation; that is the builder's job.

use std::collections::BTreeMap;

use crate::error::QueryBuilderError;

/// The names of the query parameters the parser recognises.
///
/// The names are configurable so an application can coexist with other query parameters, the
/// same way spatie/laravel-query-builder reads them from `config/query-builder.php`. The
/// bracket notation is derived from the name: the filter named `f` is read as `f[name]=value`.
///
/// ```
/// use laravel_rust_query_builder::ParseOptions;
///
/// let options = ParseOptions::default().with_filter("f").with_sort("s");
/// assert_eq!(options.filter, "f");
/// assert_eq!(options.sort, "s");
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseOptions {
    /// The name of the filter parameter; filters are read as `filter[name]=value`.
    pub filter: String,
    /// The name of the sort parameter; sorts are read as `sort=name,-id`.
    pub sort: String,
    /// The name of the include parameter; includes are read as `include=posts.comments`.
    pub include: String,
    /// The name of the fields parameter; fields are read as `fields[resource]=id,name`.
    pub fields: String,
    /// The name of the pagination parameter; the page is read as `page[number]=2`.
    pub page: String,
}

impl Default for ParseOptions {
    fn default() -> Self {
        Self {
            filter: "filter".to_string(),
            sort: "sort".to_string(),
            include: "include".to_string(),
            fields: "fields".to_string(),
            page: "page".to_string(),
        }
    }
}

impl ParseOptions {
    /// Sets the name of the filter parameter.
    pub fn with_filter(mut self, name: impl Into<String>) -> Self {
        self.filter = name.into();
        self
    }

    /// Sets the name of the sort parameter.
    pub fn with_sort(mut self, name: impl Into<String>) -> Self {
        self.sort = name.into();
        self
    }

    /// Sets the name of the include parameter.
    pub fn with_include(mut self, name: impl Into<String>) -> Self {
        self.include = name.into();
        self
    }

    /// Sets the name of the fields parameter.
    pub fn with_fields(mut self, name: impl Into<String>) -> Self {
        self.fields = name.into();
        self
    }

    /// Sets the name of the pagination parameter.
    pub fn with_page(mut self, name: impl Into<String>) -> Self {
        self.page = name.into();
        self
    }
}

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
    /// `filter[name]` values, in the order each name first appeared, **not split**: the
    /// delimiter that separates the values of a filter is configured in the builder, so the raw
    /// value is kept until the filter is resolved (#36). `None` is the root filter (rejected by
    /// validation, but represented so the builder can report it precisely).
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
        Self::parse_with(input, &ParseOptions::default())
    }

    /// Parses a raw query string with custom parameter names.
    ///
    /// The names come from [`ParseOptions`]; the bracket notation is derived from them, so the
    /// filter named `f` is read as `f[name]=value`. Parameters that do not match the configured
    /// names are ignored, exactly as unknown parameters are with the default names.
    pub fn parse_with(input: &str, options: &ParseOptions) -> Result<Self, QueryBuilderError> {
        let mut params = Self::default();
        let input = input.strip_prefix('?').unwrap_or(input);
        if input.is_empty() {
            return Ok(params);
        }
        for (key, value) in form_urlencoded::parse(input.as_bytes()) {
            params.ingest_pair(key.as_ref(), value.as_ref(), options)?;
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
        Self::from_pairs_with(pairs, &ParseOptions::default())
    }

    /// Builds params from already-decoded key/value pairs with custom parameter names.
    ///
    /// This is the counterpart of [`Self::parse_with`] for framework extractors that expose
    /// query params as a map or iterator.
    pub fn from_pairs_with<I, K, V>(
        pairs: I,
        options: &ParseOptions,
    ) -> Result<Self, QueryBuilderError>
    where
        I: IntoIterator<Item = (K, V)>,
        K: AsRef<str>,
        V: AsRef<str>,
    {
        let mut params = Self::default();
        for (key, value) in pairs {
            params.ingest_pair(key.as_ref(), value.as_ref(), options)?;
        }
        Ok(params)
    }

    fn ingest_pair(
        &mut self,
        key: &str,
        value: &str,
        options: &ParseOptions,
    ) -> Result<(), QueryBuilderError> {
        if key == options.filter {
            return Err(QueryBuilderError::MalformedQuery(format!(
                "{} must use bracket notation, e.g. {}[name]=value",
                options.filter, options.filter
            )));
        }
        if key == options.sort {
            push_list(&mut self.sorts, value, &options.sort)?;
            return Ok(());
        }
        if key == options.include {
            push_list(&mut self.includes, value, &options.include)?;
            return Ok(());
        }
        if key == options.fields {
            let values = parse_list(value, &options.fields)?;
            self.fields.entry(None).or_default().extend(values);
            return Ok(());
        }

        let filter_prefix = bracket_prefix(&options.filter);
        if let Some(name) = parse_bracket_key(key, &filter_prefix, &options.filter)? {
            // The value is kept raw: the delimiter that splits it is configured in the builder,
            // where the filter is already known (#36). An empty value is kept too: the builder
            // decides whether the filter accepts it (#45).
            let raw = value.trim();
            self.filters.entry(name).or_default().push(raw.to_owned());
            return Ok(());
        }
        let fields_prefix = bracket_prefix(&options.fields);
        if let Some(name) = parse_bracket_key(key, &fields_prefix, &options.fields)? {
            let values = parse_list(value, &format!("{}[{name}]", options.fields))?;
            self.fields.entry(Some(name)).or_default().extend(values);
            return Ok(());
        }
        if key == options.page {
            return Err(QueryBuilderError::MalformedQuery(format!(
                "{} must use bracket notation, e.g. {}[number]=2",
                options.page, options.page
            )));
        }
        let page_prefix = bracket_prefix(&options.page);
        if let Some(name) = parse_bracket_key(key, &page_prefix, &options.page)? {
            let is_number = match name.as_str() {
                "number" => true,
                "size" => false,
                _ => {
                    return Err(QueryBuilderError::MalformedQuery(format!(
                        "`{}[{name}]` is not a valid pagination parameter",
                        options.page
                    )));
                }
            };
            let parsed = parse_page_value(&name, value, &options.page)?;
            let page = self.page.get_or_insert_with(PageRequest::default);
            let slot = if is_number {
                &mut page.number
            } else {
                &mut page.size
            };
            if slot.replace(parsed).is_some() {
                return Err(QueryBuilderError::MalformedQuery(format!(
                    "`{}[{name}]` must not be repeated",
                    options.page
                )));
            }
            return Ok(());
        }

        if is_malformed_known_key(key, options) {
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

fn is_malformed_known_key(key: &str, options: &ParseOptions) -> bool {
    [
        &options.filter,
        &options.sort,
        &options.include,
        &options.fields,
        &options.page,
    ]
    .iter()
    .any(|name| key.starts_with(&bracket_prefix(name)))
}

/// The bracket prefix of a parameter name: the filter named `f` is read as `f[name]=value`.
fn bracket_prefix(name: &str) -> String {
    format!("{name}[")
}

/// Parses a `page[...]` value.
///
/// `parameter` is the name of the page parameter, so the error names the parameter the client
/// actually sent (`page[size]` or `p[size]`).
fn parse_page_value(name: &str, value: &str, parameter: &str) -> Result<usize, QueryBuilderError> {
    let value = value.trim();
    match value.parse::<usize>() {
        Ok(parsed) if parsed > 0 => Ok(parsed),
        _ => Err(QueryBuilderError::InvalidPaginationValue {
            parameter: format!("{parameter}[{name}]"),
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

    // RF-01.2 — the values are split by the builder, where the filter is known (#36)
    #[test]
    fn keeps_the_comma_separated_filter_value_raw() {
        let params = parse("filter[status]=active,pending");
        assert_eq!(
            params.filters.get("status").unwrap(),
            &["active,pending".to_string()]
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
    fn keeps_the_empty_filter_value() {
        // #45: the builder decides whether an empty value is allowed (#36 moved the splitting
        // to the builder for the same reason).
        let params = parse("filter[status]=");
        let status = params.filters.get("status").unwrap();
        assert_eq!(status.len(), 1);
        assert_eq!(status[0], "");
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
    fn trims_the_raw_filter_value_and_discards_empty_commas_in_the_includes() {
        let params =
            parse("filter[status]=active,%20pending%20,,&include=roles,%20posts.comments%20");
        // The filter value is kept raw (only its edges are trimmed); the tokens are trimmed when
        // the builder splits it (#36).
        assert_eq!(
            params.filters.get("status").unwrap(),
            &["active, pending ,,".to_string()]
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
            &["active,pending".to_string()]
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

    // The pagination error names the configured parameter, not always `page`.
    #[test]
    fn the_pagination_error_names_the_configured_page_parameter() {
        let options = ParseOptions::default().with_page("p");
        let err = RawQueryParams::parse_with("p[size]=0", &options).unwrap_err();
        match err {
            QueryBuilderError::InvalidPaginationValue { parameter, .. } => {
                assert_eq!(parameter, "p[size]");
            }
            other => panic!("unexpected error: {other:?}"),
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

    // #37
    #[test]
    fn the_default_parse_options_keep_the_current_parameter_names() {
        let options = ParseOptions::default();
        assert_eq!(options.filter, "filter");
        assert_eq!(options.sort, "sort");
        assert_eq!(options.include, "include");
        assert_eq!(options.fields, "fields");
        assert_eq!(options.page, "page");
    }

    #[test]
    fn parses_with_custom_parameter_names() {
        let options = custom_options();
        let params = RawQueryParams::parse_with(
            "f[status]=active&s=name,-id&i=posts.comments&fl[posts]=id,title&p[number]=2",
            &options,
        )
        .unwrap();

        assert_eq!(
            params.filters.get("status").unwrap(),
            &["active".to_string()]
        );
        assert_eq!(params.sorts, ["name", "-id"]);
        assert_eq!(params.includes, ["posts.comments"]);
        assert_eq!(
            params.fields.get(&Some("posts".to_string())).unwrap(),
            &["id".to_string(), "title".to_string()]
        );
        assert_eq!(
            params.page,
            Some(PageRequest {
                number: Some(2),
                size: None,
            })
        );
    }

    #[test]
    fn ignores_parameters_that_do_not_match_the_custom_names() {
        let options = custom_options();
        let params =
            RawQueryParams::parse_with("filter[status]=active&sort=name&include=posts", &options)
                .unwrap();

        assert!(params.filters.is_empty());
        assert!(params.sorts.is_empty());
        assert!(params.includes.is_empty());
    }

    #[test]
    fn the_default_names_are_not_parsed_when_custom_names_are_used() {
        let options = custom_options();
        let params = RawQueryParams::parse_with("filter[status]=active", &options).unwrap();
        assert!(params.filters.is_empty());
    }

    #[test]
    fn a_custom_filter_name_still_rejects_the_bare_name() {
        let options = custom_options();
        let err = RawQueryParams::parse_with("f=status", &options).unwrap_err();
        assert!(matches!(err, QueryBuilderError::MalformedQuery(_)));
    }

    #[test]
    fn a_custom_sort_name_still_rejects_brackets() {
        let options = custom_options();
        let err = RawQueryParams::parse_with("s[name]=asc", &options).unwrap_err();
        assert!(matches!(err, QueryBuilderError::MalformedQuery(_)));
    }

    #[test]
    fn the_default_options_behave_like_the_current_parser() {
        let params = RawQueryParams::parse_with(
            "filter[status]=active&sort=name&include=posts&fields[posts]=id&page[size]=10",
            &ParseOptions::default(),
        )
        .unwrap();

        assert_eq!(
            params.filters.get("status").unwrap(),
            &["active".to_string()]
        );
        assert_eq!(params.sorts, ["name"]);
        assert_eq!(params.includes, ["posts"]);
        assert_eq!(
            params.fields.get(&Some("posts".to_string())).unwrap(),
            &["id".to_string()]
        );
        assert_eq!(
            params.page,
            Some(PageRequest {
                number: None,
                size: Some(10),
            })
        );
    }

    #[test]
    fn from_pairs_with_uses_the_custom_parameter_names() {
        let options = custom_options();
        let params = RawQueryParams::from_pairs_with(
            [("f[status]", "active"), ("s", "name"), ("fl[posts]", "id")],
            &options,
        )
        .unwrap();

        assert_eq!(
            params.filters.get("status").unwrap(),
            &["active".to_string()]
        );
        assert_eq!(params.sorts, ["name"]);
        assert_eq!(
            params.fields.get(&Some("posts".to_string())).unwrap(),
            &["id".to_string()]
        );
    }

    // #36
    #[test]
    fn keeps_the_raw_filter_value() {
        let params = parse("filter[status]=active,pending");
        assert_eq!(
            params.filters.get("status").unwrap(),
            &["active,pending".to_string()]
        );
    }

    #[test]
    fn trims_the_raw_filter_value() {
        let params = parse("filter[status]=%20active,pending%20");
        assert_eq!(
            params.filters.get("status").unwrap(),
            &["active,pending".to_string()]
        );
    }

    fn custom_options() -> ParseOptions {
        ParseOptions::default()
            .with_filter("f")
            .with_sort("s")
            .with_include("i")
            .with_fields("fl")
            .with_page("p")
    }
}
