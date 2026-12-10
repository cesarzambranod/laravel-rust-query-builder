//! Adapter for Laravel Rust's typed model queries.
//!
//! The feature depends on Laravel Rust 0.2.0. Applications must enable a database driver on
//! their Laravel Rust dependency; this adapter deliberately does not choose one.

use laravel::db::{Builder, Condition, Expr, all, any};
use laravel::http::Request;

use crate::QueryBuilder;
use crate::error::QueryBuilderError;
use crate::plan::{
    Aggregate, AppliedFilter, AppliedFilterGroup, AppliedSort, FilterConjunction, FilterMode,
    FilterOperator, IncludeKind, IncludePath, MAX_PAGINATION_VALUE, RelationFilterMode,
    ResolvedQueryPlan, SortDirection, TrashedMode,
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

    /// The expression that marks a row as deleted, when the model has soft deletes.
    ///
    /// It is the expression the soft-delete filter compares, `deleted_at` in the usual
    /// convention. The default is `None`: a model without soft deletes has no trashed filter.
    fn trashed_column(&self) -> Option<Expr> {
        None
    }
}

/// Applies the plan's filters and sorts to a Laravel Rust model query.
///
/// Exact filter values are compared as bound values; partial filters use Laravel Rust's escaped
/// `contains` expression. If a column is allowlisted by the core but missing from `map`, the
/// returned error identifies the missing mapping and the query is discarded.
pub fn apply_filters_and_sorts<M, Map>(
    query: Builder<M>,
    plan: &ResolvedQueryPlan<Builder<M>>,
    map: &Map,
) -> Result<Builder<M>, QueryBuilderError>
where
    Map: ColumnMap<M>,
{
    reject_relation_filters(plan)?;
    apply_filters_and_sorts_inner(query, plan, map)
}

/// Applies the filters and the sorts of the plan, without the relation filters.
fn apply_filters_and_sorts_inner<M, Map>(
    mut query: Builder<M>,
    plan: &ResolvedQueryPlan<Builder<M>>,
    map: &Map,
) -> Result<Builder<M>, QueryBuilderError>
where
    Map: ColumnMap<M>,
{
    for filter in &plan.filters {
        // The relation filters are applied by `apply_relation_filters`: the root column map
        // does not know them.
        if filter.relation.is_some() {
            continue;
        }
        query = apply_filter(query, filter, map)?;
    }
    for group in &plan.groups {
        query = apply_group(query, group, map)?;
    }
    for sort in &plan.sorts {
        query = apply_sort(query, sort, map)?;
    }
    Ok(query)
}

/// Rejects a plan that holds relation filters.
///
/// A relation filter needs the relation mapping of the application: applying the root filters
/// alone would run the query without them.
fn reject_relation_filters<M>(
    plan: &ResolvedQueryPlan<Builder<M>>,
) -> Result<(), QueryBuilderError> {
    if plan.filters.iter().any(|filter| filter.relation.is_some()) {
        return Err(QueryBuilderError::MalformedQuery(
            "the plan holds relation filters: apply them with apply_relation_filters".to_string(),
        ));
    }
    Ok(())
}

/// Applies the filters, the relation filters and the sorts of the plan.
///
/// It is the entry point for a plan that holds relation filters: the others reject it.
pub fn apply_filters_and_sorts_with_relations<M, Map, Relations>(
    query: Builder<M>,
    plan: &ResolvedQueryPlan<Builder<M>>,
    map: &Map,
    relations: &Relations,
) -> Result<Builder<M>, QueryBuilderError>
where
    Map: ColumnMap<M>,
    Relations: RelationMap<M>,
{
    let query = apply_relation_filters(query, plan, relations)?;
    apply_filters_and_sorts_inner(query, plan, map)
}

/// Applies a filter group as a single condition.
///
/// The members of an OR group are combined with `any` and the members of an AND group with
/// `all`; the groups themselves are combined with `AND`.
fn apply_group<M, Map>(
    query: Builder<M>,
    group: &AppliedFilterGroup<Builder<M>>,
    map: &Map,
) -> Result<Builder<M>, QueryBuilderError>
where
    Map: ColumnMap<M>,
{
    let mut conditions: Vec<Condition> = Vec::with_capacity(group.members.len());
    for member in &group.members {
        let column = mapped_column(map, &member.field, "filter")?;
        let condition = match &member.mode {
            FilterMode::Exact => any(group
                .values
                .iter()
                .map(|value| column.clone().eq(value.as_str()))),
            FilterMode::Partial => any(group
                .values
                .iter()
                .map(|value| column.clone().contains(value))),
            FilterMode::BeginsWith => any(group
                .values
                .iter()
                .map(|value| column.clone().starts_with(value))),
            FilterMode::EndsWith => any(group
                .values
                .iter()
                .map(|value| column.clone().ends_with(value))),
            FilterMode::Operator { operator } => match operator {
                FilterOperator::Equal => any(group
                    .values
                    .iter()
                    .map(|value| column.clone().eq(value.as_str()))),
                FilterOperator::NotEqual => match group.values.as_slice() {
                    [one] => column.ne(one.as_str()),
                    many => column.is_not_in(many.iter().map(|value| value.as_str())),
                },
                FilterOperator::LessThan => all(group
                    .values
                    .iter()
                    .map(|value| column.clone().lt(value.as_str()))),
                FilterOperator::LessThanOrEqual => all(group
                    .values
                    .iter()
                    .map(|value| column.clone().le(value.as_str()))),
                FilterOperator::GreaterThan => all(group
                    .values
                    .iter()
                    .map(|value| column.clone().gt(value.as_str()))),
                FilterOperator::GreaterThanOrEqual => all(group
                    .values
                    .iter()
                    .map(|value| column.clone().ge(value.as_str()))),
            },
            FilterMode::Custom(_) => {
                return Err(QueryBuilderError::MalformedQuery(format!(
                    "filter `{}` uses a custom handler and cannot take part in a filter group",
                    member.field
                )));
            }
            FilterMode::Scope { .. } => {
                return Err(QueryBuilderError::MalformedQuery(format!(
                    "filter `{}` uses a scope handler and cannot take part in a filter group",
                    member.field
                )));
            }
            FilterMode::Trashed(_) => {
                return Err(QueryBuilderError::MalformedQuery(format!(
                    "filter `{}` is a soft-delete filter and cannot take part in a filter group",
                    member.field
                )));
            }
        };
        conditions.push(condition);
    }

    let condition = match group.conjunction {
        FilterConjunction::Or => any(conditions),
        FilterConjunction::And => all(conditions),
    };
    Ok(query.filter(condition))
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
        FilterMode::BeginsWith => {
            let column = mapped_column(map, &filter.field, "filter")?;
            let condition = any(filter
                .values
                .iter()
                .map(|value| column.clone().starts_with(value)));
            Ok(query.filter(condition))
        }
        FilterMode::EndsWith => {
            let column = mapped_column(map, &filter.field, "filter")?;
            let condition = any(filter
                .values
                .iter()
                .map(|value| column.clone().ends_with(value)));
            Ok(query.filter(condition))
        }
        FilterMode::Operator { operator } => {
            let column = mapped_column(map, &filter.field, "filter")?;
            let values = filter.values.iter().map(|value| value.as_str());
            let condition = match operator {
                FilterOperator::Equal => any(values.map(|value| column.clone().eq(value))),
                FilterOperator::NotEqual => match filter.values.as_slice() {
                    [one] => column.ne(one.as_str()),
                    many => column.is_not_in(many.iter().map(|value| value.as_str())),
                },
                FilterOperator::LessThan => all(filter
                    .values
                    .iter()
                    .map(|value| column.clone().lt(value.as_str()))),
                FilterOperator::LessThanOrEqual => all(filter
                    .values
                    .iter()
                    .map(|value| column.clone().le(value.as_str()))),
                FilterOperator::GreaterThan => all(filter
                    .values
                    .iter()
                    .map(|value| column.clone().gt(value.as_str()))),
                FilterOperator::GreaterThanOrEqual => all(filter
                    .values
                    .iter()
                    .map(|value| column.clone().ge(value.as_str()))),
            };
            Ok(query.filter(condition))
        }
        FilterMode::Scope {
            handler,
            match_mode,
        } => {
            handler.apply(&mut query, &filter.field, &filter.values, *match_mode)?;
            Ok(query)
        }
        FilterMode::Trashed(mode) => {
            // The deleted rows and the rows that are not are both kept: no condition.
            if *mode == TrashedMode::With {
                return Ok(query);
            }
            let Some(column) = map.trashed_column() else {
                return Err(QueryBuilderError::MalformedQuery(
                    "the soft-delete filter needs a soft delete column in the column map"
                        .to_string(),
                ));
            };
            let condition = if *mode == TrashedMode::Without {
                column.is_null()
            } else {
                column.is_not_null()
            };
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

    /// Applies a count include (`include=postsCount`), or returns `None` when it is not mapped.
    fn include_count(&self, query: Builder<M>, path: &IncludePath) -> Option<Builder<M>> {
        let _ = (query, path);
        None
    }

    /// Applies an exists include (`include=postsExists`), or returns `None` when it is not mapped.
    fn include_exists(&self, query: Builder<M>, path: &IncludePath) -> Option<Builder<M>> {
        let _ = (query, path);
        None
    }

    /// Applies an aggregate include (`include=postsSum`), or returns `None` when it is not mapped.
    ///
    /// The application owns the aggregate: it knows the related entity and the column it sums.
    fn include_aggregate(
        &self,
        query: Builder<M>,
        path: &IncludePath,
        aggregate: Aggregate,
    ) -> Option<Builder<M>> {
        let _ = (query, path, aggregate);
        None
    }

    /// Applies a custom include, or returns `None` when it is not mapped.
    ///
    /// The application decides what the include does: it receives the query and the path of the
    /// requested include, and returns the query it wants.
    fn include_custom(&self, query: Builder<M>, path: &IncludePath) -> Option<Builder<M>> {
        let _ = (query, path);
        None
    }

    /// Applies a relation-scoped filter, such as `filter[posts.title]=x`.
    ///
    /// The implementation builds the condition with the typed relation (`has_where` or
    /// `doesnt_have_where`) and returns the query. `relation` is the dotted relation path
    /// (`posts`) and `column` the name of the column of the related entity. Return `None` when
    /// the relation is not mapped.
    fn filter_relation(
        &self,
        query: Builder<M>,
        relation: &str,
        column: &str,
        mode: RelationFilterMode,
        values: &[String],
    ) -> Option<Builder<M>> {
        let _ = (query, relation, column, mode, values);
        None
    }
}

/// Applies the relation-scoped filters of the plan through the relation map.
///
/// A filter whose name carries a relation path, such as `filter[posts.title]`, keeps the root
/// rows that have a related row matching the values. The root filters of the plan are not
/// touched: they are applied by [`apply_filters_and_sorts`].
pub fn apply_relation_filters<M, Relations>(
    mut query: Builder<M>,
    plan: &ResolvedQueryPlan<Builder<M>>,
    relations: &Relations,
) -> Result<Builder<M>, QueryBuilderError>
where
    Relations: RelationMap<M>,
{
    for filter in &plan.filters {
        let Some(relation) = &filter.relation else {
            continue;
        };
        let relation_path = relation.join(".");
        let mode = filter.relation_mode()?;
        query = relations
            .filter_relation(query, &relation_path, filter.column(), mode, &filter.values)
            .ok_or_else(|| {
                QueryBuilderError::MalformedQuery(format!(
                    "no Laravel Rust relation filter mapping for `{relation_path}`"
                ))
            })?;
    }
    Ok(query)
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
        let mapped = match include.kind() {
            IncludeKind::Relation => map.include(query, include),
            IncludeKind::Count => map.include_count(query, include),
            IncludeKind::Exists => map.include_exists(query, include),
            IncludeKind::Aggregate(aggregate) => map.include_aggregate(query, include, aggregate),
            IncludeKind::Custom => map.include_custom(query, include),
        };
        query = mapped.ok_or_else(|| {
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
