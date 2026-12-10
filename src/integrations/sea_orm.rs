//! SeaORM adapter helpers.
//!
//! This stays small on purpose: the core produces a validated [`crate::plan::ResolvedQueryPlan`],
//! and you map its parts to SeaORM columns/relations you trust. No SQL strings are built here.

use sea_orm::{
    ColumnTrait, Condition, EntityTrait, QueryFilter, QueryOrder, QuerySelect, Select, Value,
    sea_query::{BinOper, Expr, Func, SelectStatement, SimpleExpr},
};

use crate::error::QueryBuilderError;
use crate::plan::{
    Aggregate, AppliedFilter, AppliedFilterGroup, AppliedSort, FilterConjunction, FilterMode,
    FilterOperator, IncludeKind, IncludePath, MAX_PAGINATION_VALUE, RelationFilterMode,
    ResolvedQueryPlan, SortDirection, TrashedMode,
};

/// Resolves an allowlisted filter/sort/field name to a SeaORM column.
pub trait ColumnMap {
    /// The entity whose columns are selected/filtered/sorted.
    type Entity: EntityTrait;

    /// Returns the column for `name`, or `None` if the name is not mapped.
    fn column(&self, name: &str) -> Option<<Self::Entity as EntityTrait>::Column>;

    /// The column that marks a row as deleted, when the entity has soft deletes.
    ///
    /// It is the column the soft-delete filter compares, `deleted_at` in the usual convention.
    /// The default is `None`: an entity without soft deletes has no trashed filter.
    fn trashed_column(&self) -> Option<<Self::Entity as EntityTrait>::Column> {
        None
    }
}

/// Applies validated filters and sorts to a SeaORM `Select`.
///
/// Use this when you want the crate to handle exact/partial/custom filters and sorts, while you
/// keep column mapping explicit in your code.
pub fn apply_filters_and_sorts<M>(
    select: Select<M::Entity>,
    plan: &ResolvedQueryPlan<Select<M::Entity>>,
    map: &M,
) -> Result<Select<M::Entity>, QueryBuilderError>
where
    M: ColumnMap,
{
    reject_relation_filters(plan)?;
    apply_filters_and_sorts_inner(select, plan, map)
}

/// Applies the filters and the sorts of the plan, without the relation filters.
fn apply_filters_and_sorts_inner<M>(
    mut select: Select<M::Entity>,
    plan: &ResolvedQueryPlan<Select<M::Entity>>,
    map: &M,
) -> Result<Select<M::Entity>, QueryBuilderError>
where
    M: ColumnMap,
{
    for filter in &plan.filters {
        // The relation filters are applied by `apply_relation_filters`: the root column map
        // does not know them.
        if filter.relation.is_some() {
            continue;
        }
        select = apply_filter(select, filter, map)?;
    }
    for group in &plan.groups {
        select = apply_group(select, group, map)?;
    }
    for sort in &plan.sorts {
        select = apply_sort(select, sort, map)?;
    }
    Ok(select)
}

/// Rejects a plan that holds relation filters.
///
/// A relation filter needs the relation mapping of the application: applying the root filters
/// alone would run the query without them.
fn reject_relation_filters<E>(plan: &ResolvedQueryPlan<Select<E>>) -> Result<(), QueryBuilderError>
where
    E: EntityTrait,
{
    if plan.filters.iter().any(|filter| filter.relation.is_some()) {
        return Err(QueryBuilderError::MalformedQuery(
            "the plan holds relation filters: apply them with apply_relation_filters".to_string(),
        ));
    }
    Ok(())
}

/// Applies a filter group as a single condition.
///
/// The members of an OR group are combined with `OR` and the members of an AND group with
/// `AND`; the groups themselves are combined with `AND`.
fn apply_group<M>(
    select: Select<M::Entity>,
    group: &AppliedFilterGroup<Select<M::Entity>>,
    map: &M,
) -> Result<Select<M::Entity>, QueryBuilderError>
where
    M: ColumnMap,
{
    let mut condition = match group.conjunction {
        FilterConjunction::And => Condition::all(),
        FilterConjunction::Or => Condition::any(),
    };
    for member in &group.members {
        let expr = filter_expression(&member.field, &member.mode, &group.values, map)?;
        condition = condition.add(expr);
    }
    Ok(select.filter(condition))
}

/// Applies validated filters, sorts and root fields (`fields=id,name`) to a SeaORM `Select`.
pub fn apply_plan<M>(
    select: Select<M::Entity>,
    plan: &ResolvedQueryPlan<Select<M::Entity>>,
    map: &M,
) -> Result<Select<M::Entity>, QueryBuilderError>
where
    M: ColumnMap,
{
    reject_relation_filters(plan)?;
    apply_plan_inner(select, plan, map)
}

/// Applies the root filters, the sorts, the root fields and the pagination of the plan.
fn apply_plan_inner<M>(
    mut select: Select<M::Entity>,
    plan: &ResolvedQueryPlan<Select<M::Entity>>,
    map: &M,
) -> Result<Select<M::Entity>, QueryBuilderError>
where
    M: ColumnMap,
{
    select = apply_filters_and_sorts_inner(select, plan, map)?;
    if let Some(fields) = plan.fields.get(&None) {
        select = select.select_only();
        for field in fields {
            select = select.column(mapped_column::<M>(map, field, "root field selection")?);
        }
    }
    Ok(apply_pagination(select, plan))
}

/// Applies the whole plan: the root filters, the relation filters, the sorts, the root fields
/// and the pagination.
///
/// It is the entry point for a plan that holds relation filters: the others reject it.
pub fn apply_plan_with_relations<M, R>(
    select: Select<M::Entity>,
    plan: &ResolvedQueryPlan<Select<M::Entity>>,
    map: &M,
    relations: &R,
) -> Result<Select<M::Entity>, QueryBuilderError>
where
    M: ColumnMap,
    R: RelationFilterMap,
{
    let select = apply_relation_filters(select, plan, relations)?;
    apply_plan_inner(select, plan, map)
}

/// Applies the plan's validated `page[number]`/`page[size]` as `LIMIT`/`OFFSET`.
pub fn apply_pagination<E>(select: Select<E>, plan: &ResolvedQueryPlan<Select<E>>) -> Select<E>
where
    E: EntityTrait,
{
    let Some(pagination) = plan.pagination else {
        return select;
    };
    select
        .limit(clamp_sql_integer(
            u64::try_from(pagination.per_page).unwrap_or(u64::MAX),
        ))
        .offset(clamp_sql_integer(
            u64::try_from(pagination.offset()).unwrap_or(u64::MAX),
        ))
}

/// Resolves an allowed count or exists include to a correlated SeaORM subquery.
///
/// The application owns the subquery: it knows the related entity, the foreign key and the
/// column the root row correlates on. The crate only projects it with the right alias.
pub trait RelationMap {
    /// The subquery that counts the related rows of `relation` for each root row.
    fn count_subquery(&self, relation: &str) -> Option<SelectStatement>;

    /// The subquery that is true when `relation` has rows for each root row.
    fn exists_subquery(&self, relation: &str) -> Option<SelectStatement>;

    /// The subquery that aggregates the related rows of `relation` for each root row.
    ///
    /// The application owns the aggregate: it knows the related entity, the column and the
    /// correlation with the root row. The crate projects the subquery with the Laravel alias
    /// (`posts_sum`, `posts_max`, `posts_min` and `posts_avg`).
    fn aggregate_subquery(&self, relation: &str, aggregate: Aggregate) -> Option<SelectStatement> {
        let _ = (relation, aggregate);
        None
    }

    /// Applies a custom include to the select.
    ///
    /// The application decides what the include does: it receives the select and the name of the
    /// requested include, and returns the select it wants. Return `None` when the include is not
    /// mapped.
    fn custom_include<E: EntityTrait>(
        &self,
        select: Select<E>,
        relation: &str,
    ) -> Option<Select<E>> {
        let _ = (select, relation);
        None
    }
}

/// Applies the count and exists includes of the plan as projected columns.
///
/// The alias follows Laravel: `commentsCount` is projected as `comments_count` and
/// `commentsExists` as `comments_exists`. Relation includes are ignored: eager loading is a
/// separate step in SeaORM.
pub fn apply_includes<E, M>(
    mut select: Select<E>,
    plan: &ResolvedQueryPlan<Select<E>>,
    map: &M,
) -> Result<Select<E>, QueryBuilderError>
where
    E: EntityTrait,
    M: RelationMap,
{
    for include in &plan.includes {
        let Some(relation) = include.segments().last() else {
            continue;
        };
        match include.kind() {
            IncludeKind::Relation => {}
            IncludeKind::Count => {
                let subquery = map.count_subquery(relation).ok_or_else(|| {
                    QueryBuilderError::MalformedQuery(format!(
                        "no SeaORM count mapping for `{relation}`"
                    ))
                })?;
                let expr =
                    SimpleExpr::SubQuery(None, Box::new(subquery.into_sub_query_statement()));
                let alias = format!("{relation}_count");
                select = select.column_as(expr, alias.as_str());
            }
            IncludeKind::Exists => {
                let subquery = map.exists_subquery(relation).ok_or_else(|| {
                    QueryBuilderError::MalformedQuery(format!(
                        "no SeaORM exists mapping for `{relation}`"
                    ))
                })?;
                let alias = format!("{relation}_exists");
                select = select.column_as(Expr::exists(subquery), alias.as_str());
            }
            IncludeKind::Aggregate(aggregate) => {
                let subquery = map.aggregate_subquery(relation, aggregate).ok_or_else(|| {
                    QueryBuilderError::MalformedQuery(format!(
                        "no SeaORM {} mapping for `{relation}`",
                        aggregate.alias_suffix()
                    ))
                })?;
                let expr =
                    SimpleExpr::SubQuery(None, Box::new(subquery.into_sub_query_statement()));
                let alias = format!("{relation}_{}", aggregate.alias_suffix());
                select = select.column_as(expr, alias.as_str());
            }
            IncludeKind::Custom => {
                select = map.custom_include(select, relation).ok_or_else(|| {
                    QueryBuilderError::MalformedQuery(format!(
                        "no SeaORM custom include mapping for `{relation}`"
                    ))
                })?;
            }
        }
    }
    Ok(select)
}

/// Maps an allowlisted relation-scoped filter to the related entity's subquery.
///
/// The application owns the relation: it resolves the related entity, the column and the
/// correlation with the root row. The crate decides that the filter is a relation scope and
/// that the request name never becomes an identifier.
pub trait RelationFilterMap {
    /// The subquery that selects the related rows of `relation` that match the filter, already
    /// correlated with the root row.
    ///
    /// `relation` is the dotted relation path (`posts`), `column` the name of the column of the
    /// related entity and `values` the values the client sent.
    fn relation_filter_subquery(
        &self,
        relation: &str,
        column: &str,
        mode: RelationFilterMode,
        values: &[String],
    ) -> Option<SelectStatement>;
}

/// Applies the relation-scoped filters of the plan as correlated `EXISTS` conditions.
///
/// A filter whose name carries a relation path, such as `filter[posts.title]`, keeps the root
/// rows that have a related row matching the values. The root filters of the plan are not
/// touched: they are applied by [`apply_filters_and_sorts`].
pub fn apply_relation_filters<E, R>(
    mut select: Select<E>,
    plan: &ResolvedQueryPlan<Select<E>>,
    relations: &R,
) -> Result<Select<E>, QueryBuilderError>
where
    E: EntityTrait,
    R: RelationFilterMap,
{
    for filter in &plan.filters {
        let Some(relation) = &filter.relation else {
            continue;
        };
        let relation_path = relation.join(".");
        let mode = filter.relation_mode()?;
        let subquery = relations
            .relation_filter_subquery(&relation_path, filter.column(), mode, &filter.values)
            .ok_or_else(|| {
                QueryBuilderError::MalformedQuery(format!(
                    "no SeaORM relation filter mapping for `{relation_path}`"
                ))
            })?;
        select = select.filter(Expr::exists(subquery));
    }
    Ok(select)
}

/// The fields selected for a relation of the plan.
///
/// The relation must be included in the plan and must have selected fields: the fields of a
/// relation that is not loaded would be ignored silently.
pub fn relation_fields<'a, E>(
    plan: &'a ResolvedQueryPlan<Select<E>>,
    relation: &str,
) -> Result<&'a [String], QueryBuilderError>
where
    E: EntityTrait,
{
    let segments: Vec<&str> = relation.split('.').collect();
    let included = plan.includes.iter().any(|path| {
        path.segments().len() == segments.len()
            && path
                .segments()
                .iter()
                .map(String::as_str)
                .eq(segments.iter().copied())
    });
    if !included {
        return Err(QueryBuilderError::MalformedQuery(format!(
            "the relation `{relation}` has selected fields but it is not included"
        )));
    }
    plan.fields_for_resource(relation)
        .map(Vec::as_slice)
        .ok_or_else(|| {
            QueryBuilderError::MalformedQuery(format!(
                "the relation `{relation}` has no selected fields"
            ))
        })
}

/// Builds the select that loads a relation with only the columns the client selected.
///
/// The result is a `Select`, which SeaORM's `LoaderTrait` accepts as the statement of the
/// relation: the relation is loaded with the projected columns.
pub fn relation_select<Related, M>(
    select: Select<Related>,
    fields: &[String],
    map: &M,
) -> Result<Select<Related>, QueryBuilderError>
where
    Related: EntityTrait,
    M: ColumnMap<Entity = Related>,
{
    if fields.is_empty() {
        return Err(QueryBuilderError::MalformedQuery(
            "a relation cannot be selected without fields".to_string(),
        ));
    }
    let mut select = select.select_only();
    for field in fields {
        select = select.column(mapped_column::<M>(map, field, "relation field selection")?);
    }
    Ok(select)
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

fn apply_filter<M>(
    mut select: Select<M::Entity>,
    filter: &AppliedFilter<Select<M::Entity>>,
    map: &M,
) -> Result<Select<M::Entity>, QueryBuilderError>
where
    M: ColumnMap,
{
    if let FilterMode::Custom(handler) = &filter.mode {
        // Handler.validate() ran during resolve; apply() mutates. If apply() fails, discard select.
        handler.apply(&mut select, &filter.field, &filter.values)?;
        return Ok(select);
    }
    if let FilterMode::Trashed(mode) = &filter.mode {
        return apply_trashed(select, *mode, map);
    }
    if let FilterMode::Scope {
        handler,
        match_mode,
    } = &filter.mode
    {
        // The scope builds its own condition. If apply() fails, discard select.
        handler.apply(&mut select, &filter.field, &filter.values, *match_mode)?;
        return Ok(select);
    }
    let expr = filter_expression(&filter.field, &filter.mode, &filter.values, map)?;
    Ok(select.filter(expr))
}

/// Applies the mode of a soft-delete filter.
///
/// The soft-delete column comes from the map: the crate does not know how the entity marks a
/// deleted row.
fn apply_trashed<M>(
    select: Select<M::Entity>,
    mode: TrashedMode,
    map: &M,
) -> Result<Select<M::Entity>, QueryBuilderError>
where
    M: ColumnMap,
{
    let expr = match mode {
        // The deleted rows and the rows that are not are both kept: no condition.
        TrashedMode::With => return Ok(select),
        TrashedMode::Without | TrashedMode::Only => {
            let column = map.trashed_column().ok_or_else(|| {
                QueryBuilderError::MalformedQuery(
                    "the soft-delete filter needs a soft delete column in the column map"
                        .to_string(),
                )
            })?;
            let expr = Expr::col(column);
            if mode == TrashedMode::Without {
                expr.is_null()
            } else {
                expr.is_not_null()
            }
        }
    };
    Ok(select.filter(Condition::all().add(expr)))
}

/// Builds the condition of one filter.
///
/// The condition is built from an allowlisted column: the name never becomes part of an
/// identifier, it is resolved through the [`ColumnMap`].
fn filter_expression<M>(
    field: &str,
    mode: &FilterMode<Select<M::Entity>>,
    values: &[String],
    map: &M,
) -> Result<Condition, QueryBuilderError>
where
    M: ColumnMap,
{
    match mode {
        FilterMode::Exact => {
            let col = mapped_column::<M>(map, field, "filter")?;
            let values: Vec<Value> = values.iter().cloned().map(Value::from).collect();
            let expr = match values.as_slice() {
                [one] => col.eq(one.clone()),
                _ => col.is_in(values),
            };
            Ok(Condition::any().add(expr))
        }
        FilterMode::Partial => {
            let col = mapped_column::<M>(map, field, "filter")?;
            let mut cond = Condition::any();
            for value in values {
                let pattern = format!("%{}%", escape_like_pattern(value));
                cond = cond.add(like_condition(col, pattern));
            }
            Ok(cond)
        }
        FilterMode::BeginsWith => {
            let col = mapped_column::<M>(map, field, "filter")?;
            let mut cond = Condition::any();
            for value in values {
                let pattern = format!("{}%", escape_like_pattern(value));
                cond = cond.add(like_condition(col, pattern));
            }
            Ok(cond)
        }
        FilterMode::EndsWith => {
            let col = mapped_column::<M>(map, field, "filter")?;
            let mut cond = Condition::any();
            for value in values {
                let pattern = format!("%{}", escape_like_pattern(value));
                cond = cond.add(like_condition(col, pattern));
            }
            Ok(cond)
        }
        FilterMode::Operator { operator } => {
            let col = mapped_column::<M>(map, field, "filter")?;
            let values: Vec<Value> = values.iter().cloned().map(Value::from).collect();
            let cond = match operator {
                FilterOperator::Equal => match values.as_slice() {
                    [one] => Condition::any().add(col.eq(one.clone())),
                    _ => Condition::any().add(col.is_in(values)),
                },
                FilterOperator::NotEqual => match values.as_slice() {
                    [one] => Condition::any().add(col.ne(one.clone())),
                    _ => Condition::any().add(col.is_not_in(values)),
                },
                FilterOperator::LessThan => {
                    let mut cond = Condition::all();
                    for value in values {
                        cond = cond.add(col.lt(value));
                    }
                    cond
                }
                FilterOperator::LessThanOrEqual => {
                    let mut cond = Condition::all();
                    for value in values {
                        cond = cond.add(col.lte(value));
                    }
                    cond
                }
                FilterOperator::GreaterThan => {
                    let mut cond = Condition::all();
                    for value in values {
                        cond = cond.add(col.gt(value));
                    }
                    cond
                }
                FilterOperator::GreaterThanOrEqual => {
                    let mut cond = Condition::all();
                    for value in values {
                        cond = cond.add(col.gte(value));
                    }
                    cond
                }
            };
            Ok(cond)
        }
        FilterMode::Trashed(_) => Err(QueryBuilderError::MalformedQuery(format!(
            "filter `{field}` is a soft-delete filter and cannot be applied as a condition"
        ))),
        FilterMode::Scope { .. } => Err(QueryBuilderError::MalformedQuery(format!(
            "filter `{field}` uses a scope handler and cannot be applied as a condition"
        ))),
        FilterMode::Custom(_) => Err(QueryBuilderError::MalformedQuery(format!(
            "filter `{field}` uses a custom handler and cannot take part in a filter group"
        ))),
    }
}

/// Escapes the LIKE metacharacters of a pattern: the escape char itself, `%` and `_`.
///
/// The pattern is bound as a value, so the escaping only protects the wildcards, not the SQL.
fn escape_like_pattern(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for ch in value.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}

/// Builds `LOWER(column) LIKE LOWER(?) ESCAPE '\\'`.
///
/// The pattern is bound as a value, so only the wildcards need escaping.
fn like_condition<C: ColumnTrait>(column: C, pattern: String) -> SimpleExpr {
    let value = SimpleExpr::Value(Value::String(Some(Box::new(pattern))));
    SimpleExpr::Binary(
        Box::new(SimpleExpr::FunctionCall(Func::lower(Expr::col(
            column.as_column_ref(),
        )))),
        BinOper::Like,
        Box::new(SimpleExpr::Binary(
            Box::new(SimpleExpr::FunctionCall(Func::lower(value))),
            BinOper::Escape,
            Box::new(SimpleExpr::Constant('\\'.into())),
        )),
    )
}

fn apply_sort<M>(
    mut select: Select<M::Entity>,
    sort: &AppliedSort<Select<M::Entity>>,
    map: &M,
) -> Result<Select<M::Entity>, QueryBuilderError>
where
    M: ColumnMap,
{
    if let Some(handler) = &sort.handler {
        handler.apply(&mut select, &sort.field, sort.direction);
        return Ok(select);
    }
    let col = mapped_column::<M>(map, &sort.field, "sort")?;
    let order = match sort.direction {
        SortDirection::Asc => sea_orm::Order::Asc,
        SortDirection::Desc => sea_orm::Order::Desc,
    };
    Ok(select.order_by(col, order))
}

fn mapped_column<M>(
    map: &M,
    name: &str,
    operation: &str,
) -> Result<<M::Entity as EntityTrait>::Column, QueryBuilderError>
where
    M: ColumnMap,
{
    // Names were allowlisted by the builder; a missing mapping is a config gap, not a 400.
    map.column(name)
        .ok_or_else(|| QueryBuilderError::UnmappedColumn {
            column: name.to_owned(),
            operation: operation.to_owned(),
        })
}

/// Converts a plan sort direction to a SeaORM order.
pub fn to_sea_orm_order(direction: SortDirection) -> sea_orm::Order {
    match direction {
        SortDirection::Asc => sea_orm::Order::Asc,
        SortDirection::Desc => sea_orm::Order::Desc,
    }
}

/// Applies an exact filter after validating/parsing all values.
///
/// This mitigates D-4 for custom handlers: parse every value first, only then mutate `select`.
pub fn apply_typed_exact_filter<E, C, T, F>(
    select: Select<E>,
    column: C,
    filter_name: &str,
    values: &[String],
    parser: F,
) -> Result<Select<E>, QueryBuilderError>
where
    E: EntityTrait,
    C: ColumnTrait,
    T: Into<sea_orm::Value>,
    F: Fn(&str) -> Result<T, String>,
{
    let mut parsed = Vec::with_capacity(values.len());
    for raw in values {
        let value = parser(raw).map_err(|reason| QueryBuilderError::InvalidFilterValue {
            filter: filter_name.to_owned(),
            value: raw.clone(),
            reason,
        })?;
        parsed.push(value.into());
    }

    let expr = match parsed.as_slice() {
        [one] => column.eq(one.clone()),
        _ => column.is_in(parsed),
    };
    Ok(select.filter(expr))
}

/// Same as [`apply_typed_exact_filter`] but mutates a borrowed select (handler-friendly).
pub fn apply_typed_exact_filter_mut<E, C, T, F>(
    select: &mut Select<E>,
    column: C,
    filter_name: &str,
    values: &[String],
    parser: F,
) -> Result<(), QueryBuilderError>
where
    E: EntityTrait,
    C: ColumnTrait,
    T: Into<sea_orm::Value>,
    F: Fn(&str) -> Result<T, String>,
{
    let mut parsed = Vec::with_capacity(values.len());
    for raw in values {
        let value = parser(raw).map_err(|reason| QueryBuilderError::InvalidFilterValue {
            filter: filter_name.to_owned(),
            value: raw.clone(),
            reason,
        })?;
        parsed.push(value.into());
    }
    let expr = match parsed.as_slice() {
        [one] => column.eq(one.clone()),
        _ => column.is_in(parsed),
    };
    *select = select.clone().filter(expr);
    Ok(())
}

/// Maps the first segment of an include path to a root-entity SeaORM `Column`.
///
/// The application can use this mapping while building its entity-specific eager-load query.
/// This helper does not load related entities or guarantee a particular query count.
pub fn include_column<M>(
    include: &IncludePath,
    map: &M,
) -> Result<<M::Entity as EntityTrait>::Column, QueryBuilderError>
where
    M: ColumnMap,
{
    let first = include
        .segments()
        .first()
        .ok_or_else(|| QueryBuilderError::MalformedQuery("empty include path".to_string()))?;
    map.column(first)
        .ok_or_else(|| QueryBuilderError::UnmappedColumn {
            column: first.clone(),
            operation: "include".to_owned(),
        })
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
    use crate::builder::{FilterGroup, FilterHandler, QueryBuilder, ScopeHandler};
    use crate::plan::{Aggregate, FilterMatchMode, ResolvedPagination};
    use crate::query_params::RawQueryParams;
    use sea_orm::{DatabaseBackend, QuerySelect, QueryTrait, entity::prelude::*};

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "posts")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: i32,
        pub status: String,
        pub name: String,
        pub author_id: i32,
        pub deleted_at: Option<String>,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}

    struct Map;
    impl ColumnMap for Map {
        type Entity = Entity;
        fn column(&self, name: &str) -> Option<Column> {
            match name {
                "status" => Some(Column::Status),
                "name" => Some(Column::Name),
                "id" => Some(Column::Id),
                "author" => Some(Column::AuthorId),
                _ => None,
            }
        }
    }

    struct TrashedMap;
    impl ColumnMap for TrashedMap {
        type Entity = Entity;
        fn column(&self, name: &str) -> Option<Column> {
            match name {
                "status" => Some(Column::Status),
                "name" => Some(Column::Name),
                "id" => Some(Column::Id),
                _ => None,
            }
        }

        fn trashed_column(&self) -> Option<Column> {
            Some(Column::DeletedAt)
        }
    }

    struct EmptyMap;
    impl ColumnMap for EmptyMap {
        type Entity = Entity;
        fn column(&self, _name: &str) -> Option<Column> {
            None
        }
    }

    fn sql(select: Select<Entity>) -> String {
        select.build(DatabaseBackend::Postgres).to_string()
    }

    #[test]
    fn applies_exact_partial_and_sort() {
        let raw = RawQueryParams::parse("filter[status]=active&filter[name]=jo&sort=-id").unwrap();
        let plan = QueryBuilder::<Select<Entity>>::new()
            .allow_filter("status")
            .allow_partial_filter("name")
            .allow_sort("id")
            .resolve(&raw)
            .unwrap();

        let q = apply_filters_and_sorts(Entity::find(), &plan, &Map).unwrap();
        let s = sql(q);
        assert!(s.contains("\"status\" = 'active'"));
        assert!(
            s.contains(r#"LOWER("posts"."name") LIKE LOWER('%jo%')"#),
            "sql: {s}"
        );
        assert!(s.contains("ORDER BY \"posts\".\"id\" DESC"));
    }

    // #24
    #[test]
    fn partial_filter_lowers_both_sides_and_escapes_wildcards() {
        let raw = RawQueryParams::parse("filter[name]=Jo%hn").unwrap();
        let plan = QueryBuilder::<Select<Entity>>::new()
            .allow_partial_filter("name")
            .resolve(&raw)
            .unwrap();

        let s = sql(apply_filters_and_sorts(Entity::find(), &plan, &Map).unwrap());
        assert!(
            s.contains(r#"LOWER("posts"."name") LIKE LOWER("#),
            "sql: {s}"
        );
        assert!(s.contains(r"ESCAPE E'\\'"), "sql: {s}");
        assert!(s.contains(r"%Jo\\%hn%"), "sql: {s}");
    }

    // #27
    #[test]
    fn begins_with_filter_anchors_the_pattern_at_the_start() {
        let raw = RawQueryParams::parse("filter[name]=jo").unwrap();
        let plan = QueryBuilder::<Select<Entity>>::new()
            .allow_begins_with_filter("name")
            .resolve(&raw)
            .unwrap();

        let s = sql(apply_filters_and_sorts(Entity::find(), &plan, &Map).unwrap());
        assert!(s.contains(r"'jo%'"), "sql: {s}");
        assert!(!s.contains(r"'%jo%'"), "sql: {s}");
    }

    #[test]
    fn ends_with_filter_anchors_the_pattern_at_the_end() {
        let raw = RawQueryParams::parse("filter[name]=hn").unwrap();
        let plan = QueryBuilder::<Select<Entity>>::new()
            .allow_ends_with_filter("name")
            .resolve(&raw)
            .unwrap();

        let s = sql(apply_filters_and_sorts(Entity::find(), &plan, &Map).unwrap());
        assert!(s.contains(r"'%hn'"), "sql: {s}");
        assert!(!s.contains(r"'hn%'"), "sql: {s}");
    }

    // #25
    #[test]
    fn comparison_operators_render_their_sql_symbol() {
        let cases = [
            (FilterOperator::Equal, r#""posts"."id" = '1'"#),
            (FilterOperator::NotEqual, r#""posts"."id" <> '1'"#),
            (FilterOperator::LessThan, r#""posts"."id" < '1'"#),
            (FilterOperator::LessThanOrEqual, r#""posts"."id" <= '1'"#),
            (FilterOperator::GreaterThan, r#""posts"."id" > '1'"#),
            (FilterOperator::GreaterThanOrEqual, r#""posts"."id" >= '1'"#),
        ];
        for (operator, expected) in cases {
            let raw = RawQueryParams::parse("filter[id]=1").unwrap();
            let plan = QueryBuilder::<Select<Entity>>::new()
                .allow_filter_with_operator("id", operator)
                .resolve(&raw)
                .unwrap();

            let s = sql(apply_filters_and_sorts(Entity::find(), &plan, &Map).unwrap());
            assert!(s.contains(expected), "operator {operator:?} sql: {s}");
        }
    }

    #[test]
    fn not_equal_with_several_values_becomes_not_in() {
        let raw = RawQueryParams::parse("filter[id]=1,2").unwrap();
        let plan = QueryBuilder::<Select<Entity>>::new()
            .allow_filter_with_operator("id", FilterOperator::NotEqual)
            .resolve(&raw)
            .unwrap();

        let s = sql(apply_filters_and_sorts(Entity::find(), &plan, &Map).unwrap());
        assert!(s.contains(r#""posts"."id" NOT IN ('1', '2')"#), "sql: {s}");
    }

    // #26
    struct Relations;

    impl RelationMap for Relations {
        fn count_subquery(&self, relation: &str) -> Option<SelectStatement> {
            match relation {
                "comments" => Some(
                    Entity::find()
                        .select_only()
                        .column_as(Expr::col(Column::Id.as_column_ref()).count(), "count")
                        .into_query(),
                ),
                _ => None,
            }
        }

        fn exists_subquery(&self, relation: &str) -> Option<SelectStatement> {
            match relation {
                "comments" => Some(Entity::find().select_only().column(Column::Id).into_query()),
                _ => None,
            }
        }
    }

    // #46 and #47
    struct AggregateRelations;

    impl RelationMap for AggregateRelations {
        fn count_subquery(&self, relation: &str) -> Option<SelectStatement> {
            let _ = relation;
            None
        }

        fn exists_subquery(&self, relation: &str) -> Option<SelectStatement> {
            let _ = relation;
            None
        }

        fn aggregate_subquery(
            &self,
            relation: &str,
            aggregate: Aggregate,
        ) -> Option<SelectStatement> {
            if relation != "comments" {
                return None;
            }
            let column = Expr::col(Column::Id.as_column_ref());
            let expr = match aggregate {
                Aggregate::Sum => Expr::expr(Func::sum(column)),
                Aggregate::Max => Expr::expr(Func::max(column)),
                Aggregate::Min => Expr::expr(Func::min(column)),
                Aggregate::Avg => Expr::expr(Func::avg(Expr::col(Column::Id.as_column_ref()))),
            };
            Some(
                Entity::find()
                    .select_only()
                    .column_as(expr, "value")
                    .into_query(),
            )
        }

        fn custom_include<E: EntityTrait>(
            &self,
            select: Select<E>,
            relation: &str,
        ) -> Option<Select<E>> {
            if relation != "postsTotal" {
                return None;
            }
            Some(select.column_as(Expr::val(1), "posts_total"))
        }
    }

    #[test]
    fn an_aggregate_include_is_projected_with_the_laravel_alias() {
        let raw = RawQueryParams::parse("include=commentsSum,commentsMax").unwrap();
        let plan = QueryBuilder::<Select<Entity>>::new()
            .allow_sum_include("comments")
            .allow_max_include("comments")
            .resolve(&raw)
            .unwrap();

        let s = sql(apply_includes(Entity::find(), &plan, &AggregateRelations).unwrap());
        assert!(s.contains("comments_sum"), "sql: {s}");
        assert!(s.contains("comments_max"), "sql: {s}");
    }

    #[test]
    fn an_aggregate_without_a_mapping_is_rejected() {
        let raw = RawQueryParams::parse("include=commentsSum").unwrap();
        let plan = QueryBuilder::<Select<Entity>>::new()
            .allow_sum_include("comments")
            .resolve(&raw)
            .unwrap();

        let err = apply_includes(Entity::find(), &plan, &Relations)
            .err()
            .unwrap();
        assert!(matches!(err, QueryBuilderError::MalformedQuery(_)));
    }

    #[test]
    fn a_custom_include_is_handed_to_the_application() {
        let raw = RawQueryParams::parse("include=postsTotal").unwrap();
        let plan = QueryBuilder::<Select<Entity>>::new()
            .allow_custom_include("postsTotal")
            .resolve(&raw)
            .unwrap();

        let s = sql(apply_includes(Entity::find(), &plan, &AggregateRelations).unwrap());
        assert!(s.contains("posts_total"), "sql: {s}");
    }

    #[test]
    fn a_custom_include_without_a_mapping_is_rejected() {
        let raw = RawQueryParams::parse("include=postsTotal").unwrap();
        let plan = QueryBuilder::<Select<Entity>>::new()
            .allow_custom_include("postsTotal")
            .resolve(&raw)
            .unwrap();

        let err = apply_includes(Entity::find(), &plan, &Relations)
            .err()
            .unwrap();
        assert!(matches!(err, QueryBuilderError::MalformedQuery(_)));
    }

    #[test]
    fn count_and_exists_includes_are_projected_with_the_laravel_aliases() {
        let raw = RawQueryParams::parse("include=commentsCount,commentsExists").unwrap();
        let plan = QueryBuilder::<Select<Entity>>::new()
            .allow_count_include("comments")
            .allow_exists_include("comments")
            .resolve(&raw)
            .unwrap();

        let s = sql(apply_includes(Entity::find(), &plan, &Relations).unwrap());
        assert!(s.contains(r#""comments_count""#), "sql: {s}");
        assert!(s.contains(r#""comments_exists""#), "sql: {s}");
    }

    // #38
    #[test]
    fn an_or_group_becomes_a_parenthesised_any() {
        let raw = RawQueryParams::parse("filter[q]=John").unwrap();
        let plan = QueryBuilder::<Select<Entity>>::new()
            .allow_partial_filter("name")
            .allow_partial_filter("status")
            .allow_filter_group("q", FilterGroup::or(["name", "status"]))
            .resolve(&raw)
            .unwrap();

        let s = sql(apply_filters_and_sorts(Entity::find(), &plan, &Map).unwrap());
        assert!(
            s.contains(r#"LOWER("posts"."name") LIKE LOWER('%John%')"#),
            "sql: {s}"
        );
        assert!(
            s.contains(r#"LOWER("posts"."status") LIKE LOWER('%John%')"#),
            "sql: {s}"
        );
        assert!(s.contains(" OR "), "sql: {s}");
    }

    #[test]
    fn an_and_group_becomes_a_parenthesised_all() {
        let raw = RawQueryParams::parse("filter[q]=John").unwrap();
        let plan = QueryBuilder::<Select<Entity>>::new()
            .allow_partial_filter("name")
            .allow_partial_filter("status")
            .allow_filter_group("q", FilterGroup::and(["name", "status"]))
            .resolve(&raw)
            .unwrap();

        let s = sql(apply_filters_and_sorts(Entity::find(), &plan, &Map).unwrap());
        assert!(s.contains(" AND "), "sql: {s}");
        assert!(!s.contains(" OR "), "sql: {s}");
    }

    #[test]
    fn two_groups_are_combined_with_and() {
        let raw = RawQueryParams::parse("filter[q]=John&filter[r]=Doe").unwrap();
        let plan = QueryBuilder::<Select<Entity>>::new()
            .allow_filter("status")
            .allow_filter("name")
            .allow_filter_group("q", FilterGroup::or(["status"]))
            .allow_filter_group("r", FilterGroup::or(["name"]))
            .resolve(&raw)
            .unwrap();
        assert_eq!(plan.groups.len(), 2);

        let s = sql(apply_filters_and_sorts(Entity::find(), &plan, &Map).unwrap());
        assert!(s.contains("John"), "sql: {s}");
        assert!(s.contains("Doe"), "sql: {s}");
        assert!(s.contains(" AND "), "sql: {s}");
    }

    // #35
    struct RelationFilters;

    impl RelationFilterMap for RelationFilters {
        fn relation_filter_subquery(
            &self,
            relation: &str,
            column: &str,
            mode: RelationFilterMode,
            values: &[String],
        ) -> Option<SelectStatement> {
            if relation != "posts" || column != "name" {
                return None;
            }
            let _ = (mode, values);
            Some(
                Entity::find()
                    .select_only()
                    .column(Column::Name)
                    .into_query(),
            )
        }
    }

    struct EmptyRelationFilters;

    impl RelationFilterMap for EmptyRelationFilters {
        fn relation_filter_subquery(
            &self,
            _relation: &str,
            _column: &str,
            _mode: RelationFilterMode,
            _values: &[String],
        ) -> Option<SelectStatement> {
            None
        }
    }

    #[test]
    fn a_relation_filter_becomes_a_correlated_exists() {
        let raw = RawQueryParams::parse("filter[posts.name]=x").unwrap();
        let plan = QueryBuilder::<Select<Entity>>::new()
            .allow_relation_filter("posts.name")
            .resolve(&raw)
            .unwrap();

        let s = sql(apply_relation_filters(Entity::find(), &plan, &RelationFilters).unwrap());
        assert!(s.contains("EXISTS"), "sql: {s}");
        assert!(!s.contains("posts.name"), "sql: {s}");
    }

    // #35 review: the root filters never ignore a relation filter silently.
    #[test]
    fn the_root_filters_reject_a_plan_with_relation_filters() {
        let raw = RawQueryParams::parse("filter[posts.name]=x").unwrap();
        let plan = QueryBuilder::<Select<Entity>>::new()
            .allow_relation_filter("posts.name")
            .resolve(&raw)
            .unwrap();

        let err = apply_filters_and_sorts(Entity::find(), &plan, &Map)
            .err()
            .unwrap();
        assert!(matches!(err, QueryBuilderError::MalformedQuery(_)));

        let err = apply_plan(Entity::find(), &plan, &Map).err().unwrap();
        assert!(matches!(err, QueryBuilderError::MalformedQuery(_)));
    }

    #[test]
    fn the_combined_function_applies_the_relation_filters() {
        let raw = RawQueryParams::parse("filter[posts.name]=x&filter[status]=active").unwrap();
        let plan = QueryBuilder::<Select<Entity>>::new()
            .allow_relation_filter("posts.name")
            .allow_filter("status")
            .resolve(&raw)
            .unwrap();

        let s =
            sql(apply_plan_with_relations(Entity::find(), &plan, &Map, &RelationFilters).unwrap());
        assert!(s.contains("EXISTS"), "sql: {s}");
        assert!(s.contains("\"status\" = 'active'"), "sql: {s}");
    }

    #[test]
    fn a_relation_filter_without_a_mapping_is_rejected() {
        let raw = RawQueryParams::parse("filter[posts.name]=x").unwrap();
        let plan = QueryBuilder::<Select<Entity>>::new()
            .allow_relation_filter("posts.name")
            .resolve(&raw)
            .unwrap();

        let err = apply_relation_filters(Entity::find(), &plan, &EmptyRelationFilters)
            .err()
            .unwrap();
        assert!(matches!(err, QueryBuilderError::MalformedQuery(_)));
    }

    // #39 review
    #[test]
    fn a_relation_select_without_fields_is_rejected() {
        let err = relation_select(Entity::find(), &[], &Map).err().unwrap();
        assert!(matches!(err, QueryBuilderError::MalformedQuery(_)));
    }

    // #39 review: the include paths match exactly.
    #[test]
    fn the_fields_of_a_nested_relation_need_the_nested_include() {
        let raw = RawQueryParams::parse("include=author.posts&fields[author.posts]=id").unwrap();
        let plan = QueryBuilder::<Select<Entity>>::new()
            .allow_include("author.posts")
            .allow_fields("author.posts", ["id"])
            .resolve(&raw)
            .unwrap();

        assert!(relation_fields(&plan, "author.posts").is_ok());
        assert!(relation_fields(&plan, "author").is_err());
    }

    // #39
    #[test]
    fn the_fields_of_a_relation_are_projected_in_its_select() {
        let raw = RawQueryParams::parse("include=comments&fields[comments]=id,name").unwrap();
        let plan = QueryBuilder::<Select<Entity>>::new()
            .allow_include("comments")
            .allow_fields("comments", ["id", "name"])
            .resolve(&raw)
            .unwrap();

        let fields = relation_fields(&plan, "comments").unwrap();
        assert_eq!(fields.len(), 2);
        assert_eq!(fields[0], "id");
        assert_eq!(fields[1], "name");

        // The select is the statement the application loads the relation with.
        let s = sql(relation_select(Entity::find(), fields, &Map).unwrap());
        assert!(
            s.contains(r#"SELECT "posts"."id", "posts"."name""#),
            "sql: {s}"
        );
    }

    #[test]
    fn the_fields_of_a_relation_that_is_not_included_are_rejected() {
        let raw = RawQueryParams::parse("fields[comments]=id").unwrap();
        let plan = QueryBuilder::<Select<Entity>>::new()
            .allow_fields("comments", ["id"])
            .resolve(&raw)
            .unwrap();

        let err = relation_fields(&plan, "comments").err().unwrap();
        assert!(matches!(err, QueryBuilderError::MalformedQuery(_)));
    }

    #[test]
    fn a_relation_without_selected_fields_is_rejected() {
        let raw = RawQueryParams::parse("include=comments").unwrap();
        let plan = QueryBuilder::<Select<Entity>>::new()
            .allow_include("comments")
            .resolve(&raw)
            .unwrap();

        let err = relation_fields(&plan, "comments").err().unwrap();
        assert!(matches!(err, QueryBuilderError::MalformedQuery(_)));
    }

    // #42
    #[test]
    fn a_scope_filter_is_applied_by_the_adapter() {
        struct Popular;
        impl ScopeHandler<Select<Entity>> for Popular {
            fn apply(
                &self,
                ctx: &mut Select<Entity>,
                field: &str,
                values: &[String],
                mode: FilterMatchMode,
            ) -> Result<(), QueryBuilderError> {
                let column = match field {
                    "popular" => Column::Status,
                    _ => return Err(QueryBuilderError::DisallowedFilter(field.into())),
                };
                let value = values.first().cloned().unwrap_or_default();
                let condition = match mode {
                    FilterMatchMode::Exact => column.eq(value),
                    FilterMatchMode::Partial => column.contains(value),
                    _ => column.eq(value),
                };
                *ctx = ctx.clone().filter(condition);
                Ok(())
            }
        }

        let raw = RawQueryParams::parse("filter[popular]=active").unwrap();
        let plan = QueryBuilder::<Select<Entity>>::new()
            .allow_scope_filter("popular", Popular)
            .resolve(&raw)
            .unwrap();

        let s = sql(apply_filters_and_sorts(Entity::find(), &plan, &Map).unwrap());
        assert!(s.contains("\"status\" = 'active'"), "sql: {s}");
    }

    // #43
    #[test]
    fn a_trashed_filter_applies_the_soft_delete_column() {
        let raw = RawQueryParams::parse("filter[trashed]=only").unwrap();
        let plan = QueryBuilder::<Select<Entity>>::new()
            .allow_trashed_filter("trashed")
            .resolve(&raw)
            .unwrap();

        let s = sql(apply_filters_and_sorts(Entity::find(), &plan, &TrashedMap).unwrap());
        assert!(s.contains("\"deleted_at\" IS NOT NULL"), "sql: {s}");

        let raw = RawQueryParams::parse("filter[trashed]=without").unwrap();
        let plan = QueryBuilder::<Select<Entity>>::new()
            .allow_trashed_filter("trashed")
            .resolve(&raw)
            .unwrap();

        let s = sql(apply_filters_and_sorts(Entity::find(), &plan, &TrashedMap).unwrap());
        assert!(s.contains("\"deleted_at\" IS NULL"), "sql: {s}");
    }

    #[test]
    fn a_trashed_filter_without_a_soft_delete_column_is_rejected() {
        let raw = RawQueryParams::parse("filter[trashed]=only").unwrap();
        let plan = QueryBuilder::<Select<Entity>>::new()
            .allow_trashed_filter("trashed")
            .resolve(&raw)
            .unwrap();

        let err = apply_filters_and_sorts(Entity::find(), &plan, &Map)
            .err()
            .unwrap();
        assert!(matches!(err, QueryBuilderError::MalformedQuery(_)));
    }

    // #44
    #[test]
    fn an_aliased_filter_is_mapped_with_the_internal_name() {
        struct InternalMap;
        impl ColumnMap for InternalMap {
            type Entity = Entity;
            fn column(&self, name: &str) -> Option<Column> {
                match name {
                    "search" => Some(Column::Status),
                    _ => None,
                }
            }
        }

        let raw = RawQueryParams::parse("filter[q]=active").unwrap();
        let plan = QueryBuilder::<Select<Entity>>::new()
            .allow_filter_with_alias("q", "search")
            .resolve(&raw)
            .unwrap();

        let s = sql(apply_filters_and_sorts(Entity::find(), &plan, &InternalMap).unwrap());
        assert!(s.contains("\"status\" = 'active'"), "sql: {s}");
    }

    #[test]
    fn applies_in_for_multiple_exact_values() {
        let raw = RawQueryParams::parse("filter[status]=active,pending").unwrap();
        let plan = QueryBuilder::<Select<Entity>>::new()
            .allow_filter("status")
            .resolve(&raw)
            .unwrap();
        let s = sql(apply_filters_and_sorts(Entity::find(), &plan, &Map).unwrap());
        assert!(s.contains("\"status\" IN ('active', 'pending')"));
    }

    #[test]
    fn custom_handler_can_mutate_select() {
        struct NameIs;
        impl FilterHandler<Select<Entity>> for NameIs {
            fn apply(
                &self,
                ctx: &mut Select<Entity>,
                field: &str,
                values: &[String],
            ) -> Result<(), QueryBuilderError> {
                let col = match field {
                    "name" => Column::Name,
                    _ => return Err(QueryBuilderError::DisallowedFilter(field.into())),
                };
                let v = values.first().cloned().unwrap_or_default();
                *ctx = ctx.clone().filter(col.eq(v));
                Ok(())
            }
        }

        let raw = RawQueryParams::parse("filter[name]=x").unwrap();
        let plan = QueryBuilder::<Select<Entity>>::new()
            .allow_custom_filter("name", NameIs)
            .resolve(&raw)
            .unwrap();
        let s = sql(apply_filters_and_sorts(Entity::find(), &plan, &Map).unwrap());
        assert!(s.contains("\"name\" = 'x'"));
    }

    #[test]
    fn missing_column_mapping_errors() {
        let raw = RawQueryParams::parse("filter[status]=active").unwrap();
        let plan = QueryBuilder::<Select<Entity>>::new()
            .allow_filter("status")
            .resolve(&raw)
            .unwrap();
        let err = apply_filters_and_sorts(Entity::find(), &plan, &EmptyMap)
            .err()
            .unwrap();
        assert!(matches!(
            err,
            QueryBuilderError::UnmappedColumn {
                column,
                operation,
            } if column == "status" && operation == "filter"
        ));
    }

    #[test]
    fn missing_sort_and_root_field_mappings_report_their_operation() {
        let sort_plan = QueryBuilder::<Select<Entity>>::new()
            .allow_sort("status")
            .resolve_str("sort=status")
            .unwrap();
        let sort_err = apply_filters_and_sorts(Entity::find(), &sort_plan, &EmptyMap)
            .err()
            .unwrap();
        assert!(matches!(
            sort_err,
            QueryBuilderError::UnmappedColumn {
                column,
                operation,
            } if column == "status" && operation == "sort"
        ));

        let fields_plan = QueryBuilder::<Select<Entity>>::new()
            .allow_root_fields(["status"])
            .resolve_str("fields=status")
            .unwrap();
        let fields_err = apply_plan(Entity::find(), &fields_plan, &EmptyMap)
            .err()
            .unwrap();
        assert!(matches!(
            fields_err,
            QueryBuilderError::UnmappedColumn {
                column,
                operation,
            } if column == "status" && operation == "root field selection"
        ));
    }

    #[test]
    fn applies_root_fields_selection() {
        let raw = RawQueryParams::parse("fields=id,name").unwrap();
        let plan = QueryBuilder::<Select<Entity>>::new()
            .allow_root_fields(["id", "name"])
            .resolve(&raw)
            .unwrap();
        let s = sql(apply_plan(Entity::find(), &plan, &Map).unwrap());
        assert!(s.contains(r#"SELECT "posts"."id", "posts"."name" FROM "posts""#));
    }

    #[test]
    fn apply_plan_applies_pagination_limit_and_offset() {
        let plan = QueryBuilder::<Select<Entity>>::new()
            .allow_pagination()
            .resolve_str("page[number]=3&page[size]=10")
            .unwrap();

        let s = sql(apply_plan(Entity::find(), &plan, &Map).unwrap());
        assert!(s.contains("LIMIT 10"));
        assert!(s.contains("OFFSET 20"));
    }

    #[test]
    fn apply_pagination_clamps_values_beyond_the_representable_range() {
        let plan = ResolvedQueryPlan {
            filters: Vec::new(),
            groups: Vec::new(),
            sorts: Vec::new(),
            includes: Vec::new(),
            fields: std::collections::BTreeMap::new(),
            pagination: Some(ResolvedPagination {
                page: usize::MAX,
                per_page: usize::MAX,
            }),
        };

        let s = sql(apply_pagination(Entity::find(), &plan));
        assert!(s.contains(&format!("LIMIT {}", i64::MAX)));
        assert!(s.contains(&format!("OFFSET {}", i64::MAX)));
    }

    #[test]
    fn apply_pagination_without_a_plan_is_a_no_op() {
        let plan = QueryBuilder::<Select<Entity>>::new()
            .resolve_str("")
            .unwrap();

        let s = sql(apply_pagination(Entity::find(), &plan));
        assert!(!s.contains("LIMIT"));
        assert!(!s.contains("OFFSET"));
    }

    #[test]
    fn include_column_maps_only_the_root_segment_of_nested_paths() {
        let include = IncludePath::new(vec!["author".into(), "posts".into()]);

        assert!(matches!(
            include_column(&include, &Map),
            Ok(Column::AuthorId)
        ));
    }

    #[test]
    fn include_column_rejects_empty_or_unmapped_paths() {
        let empty = IncludePath::new(Vec::new());
        let unmapped = IncludePath::new(vec!["unknown".into()]);

        assert!(matches!(
            include_column(&empty, &Map),
            Err(QueryBuilderError::MalformedQuery(_))
        ));
        assert!(matches!(
            include_column(&unmapped, &Map),
            Err(QueryBuilderError::UnmappedColumn {
                column,
                operation,
            }) if column == "unknown" && operation == "include"
        ));
    }

    #[test]
    fn typed_exact_filter_validates_before_mutation() {
        let err = apply_typed_exact_filter(
            Entity::find(),
            Column::Id,
            "id",
            &["1".into(), "nope".into()],
            |v| v.parse::<i32>().map_err(|e| e.to_string()),
        )
        .err()
        .unwrap();
        assert!(matches!(err, QueryBuilderError::InvalidFilterValue { .. }));

        let q = apply_typed_exact_filter(
            Entity::find(),
            Column::Id,
            "id",
            &["1".into(), "2".into()],
            |v| v.parse::<i32>().map_err(|e| e.to_string()),
        )
        .unwrap();
        let s = sql(q);
        assert!(s.contains(r#""id" IN (1, 2)"#));
    }

    #[test]
    fn typed_exact_filter_mut_validates_before_mutating_the_select() {
        let mut select = Entity::find();

        let err = apply_typed_exact_filter_mut(
            &mut select,
            Column::Id,
            "id",
            &["1".into(), "nope".into()],
            |v| v.parse::<i32>().map_err(|e| e.to_string()),
        )
        .err()
        .unwrap();
        assert!(matches!(err, QueryBuilderError::InvalidFilterValue { .. }));

        // The values were parsed before the mutation, so the select is still untouched.
        let s = sql(select.clone());
        assert!(!s.contains(r#""id" IN"#), "sql: {s}");

        apply_typed_exact_filter_mut(
            &mut select,
            Column::Id,
            "id",
            &["1".into(), "2".into()],
            |v| v.parse::<i32>().map_err(|e| e.to_string()),
        )
        .unwrap();
        let s = sql(select);
        assert!(s.contains(r#""id" IN (1, 2)"#), "sql: {s}");
    }

    #[test]
    fn converts_sort_directions_to_sea_orm_orders() {
        assert_eq!(to_sea_orm_order(SortDirection::Asc), sea_orm::Order::Asc);
        assert_eq!(to_sea_orm_order(SortDirection::Desc), sea_orm::Order::Desc);
    }
}
