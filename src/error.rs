//! The error type returned by every fallible operation in this crate.

/// A query string that cannot be parsed, or that names something the allowlists forbid.
///
/// Every variant carries the rejected identifier (field, path or value) and a reason, and none
/// reveals the allowlist. The crate does not pick HTTP status codes: applications typically map
/// the `Disallowed*` variants and `MalformedQuery` to `400 Bad Request`, `InvalidFilterValue`
/// to `422 Unprocessable Entity`, and `UnmappedColumn` to `500 Internal Server Error`.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum QueryBuilderError {
    /// A `filter[name]` parameter whose name is not an allowed filter.
    #[error("filter `{0}` is not allowed")]
    DisallowedFilter(String),
    /// A `sort` entry whose name is not an allowed sort.
    #[error("sort `{0}` is not allowed")]
    DisallowedSort(String),
    /// An `include` entry whose path is not an allowed include.
    #[error("include `{0}` is not allowed")]
    DisallowedInclude(String),
    /// A `fields` entry whose name is not an allowed field.
    #[error(
        "field `{field}` is not allowed for {context}",
        context = resource_context(.resource)
    )]
    DisallowedField {
        /// The rejected field name.
        field: String,
        /// The resource named by `fields[resource]`; `None` is the root resource.
        resource: Option<String>,
    },
    /// An allowlisted column that the adapter's `ColumnMap` does not map.
    #[error("column `{column}` has no mapping for {operation}")]
    UnmappedColumn {
        /// The column or include segment that has no mapping.
        column: String,
        /// The adapter operation that required the mapping.
        operation: String,
    },
    /// A filter value that its handler rejected.
    #[error("invalid value `{value}` for filter `{filter}`: {reason}")]
    InvalidFilterValue {
        /// The filter the value was sent to.
        filter: String,
        /// The rejected value.
        value: String,
        /// Why the handler rejected it.
        reason: String,
    },
    /// A query string that could not be parsed.
    #[error("malformed query: {0}")]
    MalformedQuery(String),
}

fn resource_context(resource: &Option<String>) -> String {
    match resource {
        Some(resource) => format!("resource `{resource}`"),
        None => "the root resource".to_string(),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    #[test]
    fn disallowed_filter_names_the_filter() {
        let err = QueryBuilderError::DisallowedFilter("status".into());
        assert_eq!(err.to_string(), "filter `status` is not allowed");
    }

    #[test]
    fn disallowed_sort_names_the_sort() {
        let err = QueryBuilderError::DisallowedSort("created_at".into());
        assert_eq!(err.to_string(), "sort `created_at` is not allowed");
    }

    #[test]
    fn disallowed_include_names_the_include() {
        let err = QueryBuilderError::DisallowedInclude("posts.comments".into());
        assert_eq!(err.to_string(), "include `posts.comments` is not allowed");
    }

    #[test]
    fn disallowed_field_names_the_root_resource() {
        let err = QueryBuilderError::DisallowedField {
            field: "title".into(),
            resource: None,
        };
        assert_eq!(
            err.to_string(),
            "field `title` is not allowed for the root resource"
        );
    }

    #[test]
    fn disallowed_field_names_the_resource() {
        let err = QueryBuilderError::DisallowedField {
            field: "title".into(),
            resource: Some("posts".into()),
        };
        assert_eq!(
            err.to_string(),
            "field `title` is not allowed for resource `posts`"
        );
    }

    #[test]
    fn invalid_filter_value_reports_filter_value_and_reason() {
        let err = QueryBuilderError::InvalidFilterValue {
            filter: "age".into(),
            value: "abc".into(),
            reason: "expected an integer".into(),
        };
        assert_eq!(
            err.to_string(),
            "invalid value `abc` for filter `age`: expected an integer"
        );
    }

    #[test]
    fn unmapped_column_names_column_and_operation() {
        let err = QueryBuilderError::UnmappedColumn {
            column: "status".into(),
            operation: "filter".into(),
        };
        assert_eq!(err.to_string(), "column `status` has no mapping for filter");
    }

    #[test]
    fn malformed_query_reports_the_reason() {
        let err = QueryBuilderError::MalformedQuery("filter[] has an empty key".into());
        assert_eq!(
            err.to_string(),
            "malformed query: filter[] has an empty key"
        );
    }

    #[test]
    fn errors_implement_std_error() {
        fn assert_error<E: std::error::Error>(_: &E) {}
        assert_error(&QueryBuilderError::MalformedQuery("x".into()));
    }
}
