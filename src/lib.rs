//! Type-safe, allowlist-driven query building from HTTP query strings.
//!
//! The core is framework-agnostic: [`RawQueryParams`] is parsed from a query string,
//! [`QueryBuilder`] validates it against allowlists, and the resulting [`ResolvedQueryPlan`] is
//! handed to an integration layer.
#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

pub mod builder;
pub mod error;
pub mod integrations;
pub mod plan;
pub mod query_params;

pub use builder::{FilterGroup, FilterHandler, QueryBuilder, ScopeHandler, SortHandler};
pub use error::QueryBuilderError;
pub use plan::{
    Aggregate, AppliedFilter, AppliedFilterGroup, AppliedSort, FilterConjunction,
    FilterGroupMember, FilterMatchMode, FilterMode, FilterOperator, IncludeKind, IncludePath,
    RelationFilterMode, ResolvedPagination, ResolvedQueryPlan, SortDirection, TrashedMode,
};
pub use query_params::{PageRequest, ParseOptions, RawQueryParams};
