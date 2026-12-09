//! Adapter for Laravel Rust's typed model queries.
//!
//! The feature depends on Laravel Rust 0.2.0. Applications must enable a database driver on
//! their Laravel Rust dependency; this adapter deliberately does not choose one.

use laravel::db::{Builder, Expr, any};
use laravel::http::Request;

use crate::QueryBuilder;
use crate::error::QueryBuilderError;
use crate::plan::{
    AppliedFilter, AppliedSort, FilterMode, IncludePath, MAX_PAGINATION_VALUE, ResolvedQueryPlan,
    SortDirection,
};

/// Resolves the raw query string from a Laravel Rust request with the core parser and allowlists.
pub fn resolve_request<M>(
    builder: &QueryBuilder<Builder<M>>,
    request: &Request,
) -> Result<ResolvedQueryPlan<Builder<M>>, QueryBuilderError> {
    builder.resolve_str(request.uri().query().unwrap_or_default())
}

/// Maps an allowlisted filter or sort name to an application-defined Laravel Rust expression.
///
/// Return expressions only for known names. The incoming name has already passed the core
/// allowlist, but it must not be used to construct a column expression dynamically.
pub trait ColumnMap<M> {
    /// Returns the trusted expression for `name`, or `None` when it is not mapped.
    fn column(&self, name: &str) -> Option<Expr>;
}

/// Applies the plan's filters and sorts to a Laravel Rust model query.
///
/// Exact filter values are compared as bound values; partial filters use Laravel Rust's escaped
/// `contains` expression. If a column is allowlisted by the core but missing from `map`, the
/// returned error identifies the missing mapping and the query is discarded.
pub fn apply_filters_and_sorts<M, Map>(
    mut query: Builder<M>,
    plan: &ResolvedQueryPlan<Builder<M>>,
    map: &Map,
) -> Result<Builder<M>, QueryBuilderError>
where
    Map: ColumnMap<M>,
{
    for filter in &plan.filters {
        query = apply_filter(query, filter, map)?;
    }
    for sort in &plan.sorts {
        query = apply_sort(query, sort, map)?;
    }
    Ok(query)
}

fn apply_filter<M, Map>(
    mut query: Builder<M>,
    filter: &AppliedFilter<Builder<M>>,
    map: &Map,
) -> Result<Builder<M>, QueryBuilderError>
where
    Map: ColumnMap<M>,
{
    match &filter.mode {
        FilterMode::Exact => {
            let column = mapped_column(map, &filter.field, "filter")?;
            let condition = any(filter
                .values
                .iter()
                .map(|value| column.clone().eq(value.as_str())));
            Ok(query.filter(condition))
        }
        FilterMode::Partial => {
            let column = mapped_column(map, &filter.field, "filter")?;
            let condition = any(filter
                .values
                .iter()
                .map(|value| column.clone().contains(value)));
            Ok(query.filter(condition))
        }
        FilterMode::Custom(handler) => {
            handler.apply(&mut query, &filter.field, &filter.values)?;
            Ok(query)
        }
    }
}

fn apply_sort<M, Map>(
    mut query: Builder<M>,
    sort: &AppliedSort<Builder<M>>,
    map: &Map,
) -> Result<Builder<M>, QueryBuilderError>
where
    Map: ColumnMap<M>,
{
    if let Some(handler) = &sort.handler {
        handler.apply(&mut query, &sort.field, sort.direction);
        return Ok(query);
    }

    let column = mapped_column(map, &sort.field, "sort")?;
    let order = match sort.direction {
        SortDirection::Asc => column.asc(),
        SortDirection::Desc => column.desc(),
    };
    Ok(query.order_by(order))
}

/// Maps an allowlisted include path to a query using generated, typed Laravel Rust relations.
///
/// Implementations should match exact paths and use `Builder::with` with the model's generated
/// relation methods. Return `None` when the path is not mapped.
pub trait RelationMap<M> {
    /// Applies one exact include path, or returns `None` when it is not mapped.
    fn include(&self, query: Builder<M>, path: &IncludePath) -> Option<Builder<M>>;
}

/// Applies the plan's validated `page[number]`/`page[size]` as `LIMIT`/`OFFSET`.
pub fn apply_pagination<M>(query: Builder<M>, plan: &ResolvedQueryPlan<Builder<M>>) -> Builder<M> {
    let Some(pagination) = plan.pagination else {
        return query;
    };
    query
        .offset(clamp_sql_integer(
            u64::try_from(pagination.offset()).unwrap_or(u64::MAX),
        ))
        .limit(clamp_sql_integer(
            u64::try_from(pagination.per_page).unwrap_or(u64::MAX),
        ))
}

/// Clamps a limit/offset to the range every SQL engine accepts.
///
/// Plans built through the builder are already bounded by
/// [`MAX_PAGINATION_VALUE`], but `ResolvedQueryPlan` exposes public fields: an application can
/// build a pagination by hand, and an out-of-range value would otherwise panic inside the
/// database driver when it is encoded as a parameter.
fn clamp_sql_integer(value: u64) -> u64 {
    value.min(u64::try_from(MAX_PAGINATION_VALUE).unwrap_or(i64::MAX as u64))
}

/// Applies every validated include through an explicit relation map.
pub fn apply_includes<M, Map>(
    mut query: Builder<M>,
    plan: &ResolvedQueryPlan<Builder<M>>,
    map: &Map,
) -> Result<Builder<M>, QueryBuilderError>
where
    Map: RelationMap<M>,
{
    for include in &plan.includes {
        let path = include.segments().join(".");
        query = map.include(query, include).ok_or_else(|| {
            QueryBuilderError::MalformedQuery(format!(
                "no Laravel Rust relation mapping for `{path}`"
            ))
        })?;
    }
    Ok(query)
}

fn mapped_column<M, Map>(map: &Map, name: &str, operation: &str) -> Result<Expr, QueryBuilderError>
where
    Map: ColumnMap<M>,
{
    map.column(name)
        .ok_or_else(|| QueryBuilderError::UnmappedColumn {
            column: name.to_owned(),
            operation: operation.to_owned(),
        })
}
