//! Helpers for Laravel Rust (Axum-based) request extractors.
//!
//! Laravel Rust handlers are Axum handlers, so query params can be extracted as key/value pairs.
//! This module keeps the glue explicit and dependency-free.

use crate::integrations::http;
use crate::{ParseOptions, QueryBuilder, QueryBuilderError, RawQueryParams, ResolvedQueryPlan};

/// Parses framework-extracted key/value query pairs into [`RawQueryParams`].
pub fn params_from_pairs<I, K, V>(pairs: I) -> Result<RawQueryParams, QueryBuilderError>
where
    I: IntoIterator<Item = (K, V)>,
    K: AsRef<str>,
    V: AsRef<str>,
{
    http::params_from_pairs(&collect_pairs(pairs))
}

/// Parses framework-extracted key/value query pairs with custom parameter names.
///
/// The names come from [`ParseOptions`]; the bracket notation is derived from them, so the
/// filter named `f` is read as `f[name]=value`.
pub fn params_from_pairs_with<I, K, V>(
    pairs: I,
    options: &ParseOptions,
) -> Result<RawQueryParams, QueryBuilderError>
where
    I: IntoIterator<Item = (K, V)>,
    K: AsRef<str>,
    V: AsRef<str>,
{
    http::params_from_pairs_with(&collect_pairs(pairs), options)
}

/// Parses and validates framework-extracted key/value query pairs.
pub fn resolve_pairs<Ctx, I, K, V>(
    builder: &QueryBuilder<Ctx>,
    pairs: I,
) -> Result<ResolvedQueryPlan<Ctx>, QueryBuilderError>
where
    I: IntoIterator<Item = (K, V)>,
    K: AsRef<str>,
    V: AsRef<str>,
{
    builder.resolve_pairs(pairs)
}

/// Parses and validates framework-extracted key/value query pairs with custom parameter names.
pub fn resolve_pairs_with<Ctx, I, K, V>(
    builder: &QueryBuilder<Ctx>,
    pairs: I,
    options: &ParseOptions,
) -> Result<ResolvedQueryPlan<Ctx>, QueryBuilderError>
where
    I: IntoIterator<Item = (K, V)>,
    K: AsRef<str>,
    V: AsRef<str>,
{
    let params = params_from_pairs_with(pairs, options)?;
    builder.resolve(&params)
}

/// Collects the extracted pairs into the owned slice the HTTP helpers take.
fn collect_pairs<I, K, V>(pairs: I) -> Vec<(String, String)>
where
    I: IntoIterator<Item = (K, V)>,
    K: AsRef<str>,
    V: AsRef<str>,
{
    pairs
        .into_iter()
        .map(|(key, value)| (key.as_ref().to_owned(), value.as_ref().to_owned()))
        .collect()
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
    use crate::{ParseOptions, QueryBuilder};

    #[test]
    fn resolves_pairs_from_extracted_query() {
        let builder = QueryBuilder::<()>::new()
            .allow_filter("status")
            .allow_sort("id")
            .default_sort("id");
        let plan = resolve_pairs(
            &builder,
            vec![
                ("filter[status]".to_string(), "active".to_string()),
                ("sort".to_string(), "-id".to_string()),
            ],
        )
        .unwrap();
        assert_eq!(plan.filters[0].field, "status");
        assert_eq!(plan.sorts[0].field, "id");
    }

    #[test]
    fn parses_extracted_pairs_with_custom_parameter_names() {
        let options = ParseOptions::default().with_filter("f").with_sort("s");
        let params = params_from_pairs_with(
            vec![
                ("f[status]".to_string(), "active".to_string()),
                ("s".to_string(), "-id".to_string()),
            ],
            &options,
        )
        .unwrap();

        let status = params.filters.get("status").unwrap();
        assert_eq!(status.len(), 1);
        assert_eq!(status[0], "active");
        assert_eq!(params.sorts, ["-id"]);
    }

    #[test]
    fn resolves_extracted_pairs_with_custom_parameter_names() {
        let options = ParseOptions::default().with_filter("f").with_sort("s");
        let builder = QueryBuilder::<()>::new()
            .allow_filter("status")
            .allow_sort("id");
        let plan = resolve_pairs_with(
            &builder,
            vec![
                ("f[status]".to_string(), "active".to_string()),
                ("s".to_string(), "-id".to_string()),
            ],
            &options,
        )
        .unwrap();
        assert_eq!(plan.filters[0].field, "status");
        assert_eq!(plan.sorts[0].field, "id");
    }

    #[test]
    fn parses_extracted_pairs_into_raw_params() {
        let params = params_from_pairs(vec![
            ("filter[status]".to_string(), "active".to_string()),
            ("sort".to_string(), "-id".to_string()),
        ])
        .unwrap();

        let status = params.filters.get("status").unwrap();
        assert_eq!(status.len(), 1);
        assert_eq!(status[0], "active");
        assert_eq!(params.sorts, ["-id"]);
    }
}
