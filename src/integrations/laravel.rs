//! Helpers for Laravel Rust (Axum-based) request extractors.
//!
//! Laravel Rust handlers are Axum handlers, so query params can be extracted as key/value pairs.
//! This module keeps the glue explicit and dependency-free.

use crate::integrations::http;
use crate::{QueryBuilder, QueryBuilderError, RawQueryParams, ResolvedQueryPlan};

/// Parses framework-extracted key/value query pairs into [`RawQueryParams`].
pub fn params_from_pairs<I, K, V>(pairs: I) -> Result<RawQueryParams, QueryBuilderError>
where
    I: IntoIterator<Item = (K, V)>,
    K: AsRef<str>,
    V: AsRef<str>,
{
    http::params_from_pairs(
        &pairs
            .into_iter()
            .map(|(key, value)| (key.as_ref().to_owned(), value.as_ref().to_owned()))
            .collect::<Vec<(String, String)>>(),
    )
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

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;
    use crate::QueryBuilder;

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
