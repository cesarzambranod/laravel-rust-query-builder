//! Framework-agnostic helpers for key/value HTTP query pairs.

use crate::{ParseOptions, QueryBuilder, QueryBuilderError, RawQueryParams, ResolvedQueryPlan};

/// Parses a slice of already-decoded HTTP query pairs.
pub fn params_from_pairs(pairs: &[(String, String)]) -> Result<RawQueryParams, QueryBuilderError> {
    RawQueryParams::from_pairs(
        pairs
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str())),
    )
}

/// Parses a slice of already-decoded HTTP query pairs with custom parameter names.
///
/// The names come from [`ParseOptions`]; the bracket notation is derived from them, so the
/// filter named `f` is read as `f[name]=value`.
pub fn params_from_pairs_with(
    pairs: &[(String, String)],
    options: &ParseOptions,
) -> Result<RawQueryParams, QueryBuilderError> {
    RawQueryParams::from_pairs_with(
        pairs
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str())),
        options,
    )
}

/// Parses and validates a slice of already-decoded HTTP query pairs.
pub fn resolve_pairs<Ctx>(
    builder: &QueryBuilder<Ctx>,
    pairs: &[(String, String)],
) -> Result<ResolvedQueryPlan<Ctx>, QueryBuilderError> {
    let params = params_from_pairs(pairs)?;
    builder.resolve(&params)
}

/// Parses and validates a slice of already-decoded HTTP query pairs with custom parameter
/// names.
pub fn resolve_pairs_with<Ctx>(
    builder: &QueryBuilder<Ctx>,
    pairs: &[(String, String)],
    options: &ParseOptions,
) -> Result<ResolvedQueryPlan<Ctx>, QueryBuilderError> {
    let params = params_from_pairs_with(pairs, options)?;
    builder.resolve(&params)
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use crate::{ParseOptions, QueryBuilder, QueryBuilderError};

    #[test]
    fn resolves_string_pairs_without_http_framework_types() {
        let builder = QueryBuilder::<()>::new()
            .allow_filter("status")
            .allow_sort("id");
        let pairs = [
            ("filter[status]".to_string(), "active,pending".to_string()),
            ("sort".to_string(), "-id".to_string()),
        ];

        let plan = super::resolve_pairs(&builder, &pairs).unwrap();
        assert_eq!(plan.filters[0].values, ["active", "pending"]);
        assert_eq!(plan.sorts[0].field, "id");
    }

    #[test]
    fn parses_pairs_with_custom_parameter_names() {
        let options = ParseOptions::default().with_filter("f").with_sort("s");
        let params = super::params_from_pairs_with(
            &[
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
    fn resolves_pairs_with_custom_parameter_names() {
        let options = ParseOptions::default().with_filter("f").with_sort("s");
        let builder = QueryBuilder::<()>::new()
            .allow_filter("status")
            .allow_sort("id");
        let pairs = [
            ("f[status]".to_string(), "active".to_string()),
            ("s".to_string(), "-id".to_string()),
        ];

        let plan = super::resolve_pairs_with(&builder, &pairs, &options).unwrap();
        assert_eq!(plan.filters[0].field, "status");
        assert_eq!(plan.sorts[0].field, "id");
    }

    #[test]
    fn rejects_disallowed_pairs_through_http_helper() {
        let builder = QueryBuilder::<()>::new();
        let pairs = [("filter[status]".to_string(), "active".to_string())];

        let err = super::resolve_pairs(&builder, &pairs).err().unwrap();
        assert_eq!(err, QueryBuilderError::DisallowedFilter("status".into()));
    }

    #[test]
    fn parses_pairs_into_raw_params() {
        let params = super::params_from_pairs(&[
            ("filter[status]".to_string(), "active,pending".to_string()),
            ("sort".to_string(), "-id".to_string()),
        ])
        .unwrap();

        // The filter value is kept raw; the builder splits it with the delimiter (#36).
        let status = params.filters.get("status").unwrap();
        assert_eq!(status.len(), 1);
        assert_eq!(status[0], "active,pending");
        assert_eq!(params.sorts, ["-id"]);
    }
}
