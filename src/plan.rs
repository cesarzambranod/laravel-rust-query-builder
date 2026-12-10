//! The validated structures a [`QueryBuilder`](crate::builder::QueryBuilder) produces.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use crate::builder::{FilterHandler, ScopeHandler, SortHandler};
use crate::error::QueryBuilderError;

/// The direction of a sort.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortDirection {
    /// Ascending order.
    Asc,
    /// Descending order.
    Desc,
}

/// A sort that passed the allowlist.
pub struct AppliedSort<Ctx> {
    /// The name of the allowed sort.
    pub field: String,
    /// The requested direction.
    pub direction: SortDirection,
    /// The handler of a custom sort; `None` sorts by the column named `field`.
    pub handler: Option<Arc<dyn SortHandler<Ctx>>>,
}

/// A comparison operator a filter applies to its column.
///
/// The operators mirror the ones spatie/laravel-query-builder exposes through
/// `AllowedFilter::operator`: the client never chooses the operator, the application registers
/// it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterOperator {
    /// `=`
    Equal,
    /// `<>`
    NotEqual,
    /// `<`
    LessThan,
    /// `<=`
    LessThanOrEqual,
    /// `>`
    GreaterThan,
    /// `>=`
    GreaterThanOrEqual,
}

impl fmt::Display for FilterOperator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Equal => "=",
            Self::NotEqual => "<>",
            Self::LessThan => "<",
            Self::LessThanOrEqual => "<=",
            Self::GreaterThan => ">",
            Self::GreaterThanOrEqual => ">=",
        })
    }
}

/// How an allowed filter interprets its values.
pub enum FilterMode<Ctx> {
    /// Values match the column exactly.
    Exact,
    /// Values match the column partially; the integration builds the pattern.
    Partial,
    /// Values match the beginning of the column.
    BeginsWith,
    /// Values match the end of the column.
    EndsWith,
    /// Values are compared with an explicit comparison operator.
    Operator {
        /// The comparison the integration applies.
        operator: FilterOperator,
    },
    /// A handler validates the values and applies the filter itself.
    Custom(Arc<dyn FilterHandler<Ctx>>),
    /// A scope: the application builds the condition with the values it receives.
    Scope {
        /// The handler that builds the scope.
        handler: Arc<dyn ScopeHandler<Ctx>>,
        /// The matching the scope applies to the values.
        match_mode: FilterMatchMode,
    },
    /// A soft-delete filter: the value the client sent decides the mode.
    Trashed(TrashedMode),
}

/// The rows a soft-delete filter keeps.
///
/// It is the counterpart of the values spatie/laravel-query-builder's `AllowedFilter::trashed`
/// understands: `with` keeps the deleted rows too, `only` keeps only them and `without` keeps
/// only the rows that are not deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrashedMode {
    /// Only the rows that are not deleted.
    Without,
    /// The rows that are deleted and the rows that are not.
    With,
    /// Only the rows that are deleted.
    Only,
}

impl<Ctx> FilterMode<Ctx> {
    /// The matching of the filter, when it is a column-based one.
    ///
    /// A custom filter and a scope build their condition themselves, so they have no matching of
    /// their own: the scope carries the matching the application registered it with.
    pub fn match_mode(&self) -> Option<FilterMatchMode> {
        match self {
            Self::Exact => Some(FilterMatchMode::Exact),
            Self::Partial => Some(FilterMatchMode::Partial),
            Self::BeginsWith => Some(FilterMatchMode::BeginsWith),
            Self::EndsWith => Some(FilterMatchMode::EndsWith),
            Self::Operator { operator } => Some(FilterMatchMode::Operator(*operator)),
            Self::Custom(_) | Self::Scope { .. } | Self::Trashed(_) => None,
        }
    }

    /// Whether the mode carries a handler that builds the condition itself.
    pub fn has_handler(&self) -> bool {
        matches!(self, Self::Custom(_) | Self::Scope { .. })
    }
}

/// How a filter matches its values, without a handler.
///
/// It is the set of matchings a column-based filter can have: the matching a scope receives and
/// the matching a relation-scoped filter is applied with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterMatchMode {
    /// The values match the column exactly.
    Exact,
    /// The values match the column partially.
    Partial,
    /// The values match the beginning of the column.
    BeginsWith,
    /// The values match the end of the column.
    EndsWith,
    /// The values are compared with an explicit comparison operator.
    Operator(FilterOperator),
}

/// The mode of a relation-scoped filter.
///
/// It mirrors the column-based filter modes of the core, minus the handlers: a handler mutates
/// the root query and cannot be applied to a related entity.
pub type RelationFilterMode = FilterMatchMode;

/// A filter that passed the allowlist.
pub struct AppliedFilter<Ctx> {
    /// The name of the allowed filter; nested filters keep their dotted path.
    pub field: String,
    /// The relation the filter is scoped to; `None` filters the root resource.
    ///
    /// A filter registered with `allow_relation_filter` is scoped to the relation its name
    /// carries: `filter[posts.title]` is scoped to the `posts` relation and the root rows are
    /// kept when the relation has a row whose `title` matches.
    pub relation: Option<Vec<String>>,
    /// How the values are interpreted.
    pub mode: FilterMode<Ctx>,
    /// The values, in the order received.
    pub values: Vec<String>,
}

impl<Ctx> AppliedFilter<Ctx> {
    /// The column the filter compares.
    ///
    /// The column of a relation-scoped filter belongs to the related entity, not to the root
    /// one, so it is the last segment of the name. The column of a filter of the root
    /// resource is the whole name, even when it has dots.
    pub fn column(&self) -> &str {
        match &self.relation {
            Some(_) => self.field.rsplit('.').next().unwrap_or(self.field.as_str()),
            None => self.field.as_str(),
        }
    }

    /// The mode of a relation-scoped filter.
    ///
    /// A custom handler mutates the root query and cannot be applied to a related entity, so it
    /// is rejected.
    pub fn relation_mode(&self) -> Result<RelationFilterMode, QueryBuilderError> {
        match &self.mode {
            FilterMode::Exact => Ok(RelationFilterMode::Exact),
            FilterMode::Partial => Ok(RelationFilterMode::Partial),
            FilterMode::BeginsWith => Ok(RelationFilterMode::BeginsWith),
            FilterMode::EndsWith => Ok(RelationFilterMode::EndsWith),
            FilterMode::Operator { operator } => Ok(RelationFilterMode::Operator(*operator)),
            FilterMode::Custom(_) => Err(QueryBuilderError::MalformedQuery(format!(
                "filter `{}` uses a custom handler and cannot be scoped to a relation",
                self.field
            ))),
            FilterMode::Scope { .. } => Err(QueryBuilderError::MalformedQuery(format!(
                "filter `{}` uses a scope handler and cannot be scoped to a relation",
                self.field
            ))),
            FilterMode::Trashed(_) => Err(QueryBuilderError::MalformedQuery(format!(
                "filter `{}` is a soft-delete filter and cannot be scoped to a relation",
                self.field
            ))),
        }
    }

    /// The comparison operator of the filter, when it has one.
    ///
    /// Exact filters compare with `=`; partial, prefix, suffix and custom filters have no
    /// operator.
    pub fn operator(&self) -> Option<FilterOperator> {
        match &self.mode {
            FilterMode::Exact => Some(FilterOperator::Equal),
            FilterMode::Operator { operator } => Some(*operator),
            FilterMode::Partial
            | FilterMode::BeginsWith
            | FilterMode::EndsWith
            | FilterMode::Custom(_)
            | FilterMode::Scope { .. }
            | FilterMode::Trashed(_) => None,
        }
    }
}

/// How the members of a filter group are combined.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterConjunction {
    /// Every member must match: `(a AND b)`.
    And,
    /// At least one member must match: `(a OR b)`.
    Or,
}

/// One member of a filter group.
pub struct FilterGroupMember<Ctx> {
    /// The name of the allowed filter the member stands for.
    pub field: String,
    /// How the values of the group are interpreted by this member.
    pub mode: FilterMode<Ctx>,
}

/// A group of filters that the client addresses with one parameter.
///
/// The client sends the group as `filter[name]=value`. Every member is compared with those
/// values and the members are combined with the group's conjunction.
pub struct AppliedFilterGroup<Ctx> {
    /// The name the client sent, as `filter[name]`.
    pub name: String,
    /// How the members are combined.
    pub conjunction: FilterConjunction,
    /// The values sent for the group; every member is compared against them.
    pub values: Vec<String>,
    /// The members of the group, in the order they were registered.
    pub members: Vec<FilterGroupMember<Ctx>>,
}

/// The largest page size or offset the core accepts.
///
/// SQL engines store `LIMIT`/`OFFSET` in signed 64-bit integers, so a plan whose page size or
/// offset does not fit in `i64` cannot be applied by any adapter. The core rejects such values
/// with [`QueryBuilderError::InvalidPaginationValue`](crate::error::QueryBuilderError) instead of
/// letting an adapter fail at query time.
pub const MAX_PAGINATION_VALUE: usize = i64::MAX as usize;

/// A validated pagination request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolvedPagination {
    /// The 1-based page number.
    pub page: usize,
    /// The maximum number of rows on each page.
    pub per_page: usize,
}

impl ResolvedPagination {
    /// The number of rows to skip before this page.
    pub fn offset(&self) -> usize {
        self.page.saturating_sub(1).saturating_mul(self.per_page)
    }
}

/// What an include does with its relation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum IncludeKind {
    /// Eager-load the related rows.
    #[default]
    Relation,
    /// Count the related rows.
    Count,
    /// Check whether related rows exist.
    Exists,
    /// Aggregate the related rows.
    Aggregate(Aggregate),
    /// An include the application resolves itself.
    Custom,
}

/// The aggregate an include projects next to the root row.
///
/// It is the counterpart of the aggregates of spatie/laravel-query-builder: `include=postsSum`,
/// `include=postsMax`, `include=postsMin` and `include=postsAvg`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Aggregate {
    /// The sum of the related column.
    Sum,
    /// The highest value of the related column.
    Max,
    /// The lowest value of the related column.
    Min,
    /// The average of the related column.
    Avg,
}

impl Aggregate {
    /// The suffix the client sends: `include=postsSum`.
    pub fn request_suffix(&self) -> &'static str {
        match self {
            Self::Sum => "Sum",
            Self::Max => "Max",
            Self::Min => "Min",
            Self::Avg => "Avg",
        }
    }

    /// The suffix of the projected alias: `posts_sum`.
    pub fn alias_suffix(&self) -> &'static str {
        match self {
            Self::Sum => "sum",
            Self::Max => "max",
            Self::Min => "min",
            Self::Avg => "avg",
        }
    }
}

/// A validated include path, split into relation names.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct IncludePath {
    segments: Vec<String>,
    kind: IncludeKind,
}

impl IncludePath {
    /// Builds a path from its relation names, outermost first.
    pub fn new(segments: Vec<String>) -> Self {
        Self {
            segments,
            kind: IncludeKind::Relation,
        }
    }

    /// Builds a path that counts the related rows, or checks whether they exist.
    pub fn with_kind(segments: Vec<String>, kind: IncludeKind) -> Self {
        Self { segments, kind }
    }

    /// The relation names, outermost first.
    pub fn segments(&self) -> &[String] {
        &self.segments
    }

    /// What the include does with the relation.
    pub fn kind(&self) -> IncludeKind {
        self.kind
    }
}

/// The fully validated query, ready to be applied to a `Ctx`.
pub struct ResolvedQueryPlan<Ctx> {
    /// Filters to apply, ordered by filter name.
    pub filters: Vec<AppliedFilter<Ctx>>,
    /// Filter groups to apply, ordered by group name.
    pub groups: Vec<AppliedFilterGroup<Ctx>>,
    /// Sorts to apply, in the order requested.
    pub sorts: Vec<AppliedSort<Ctx>>,
    /// Relations to eager-load.
    pub includes: Vec<IncludePath>,
    /// Fields to select per resource; `None` is the root resource.
    pub fields: BTreeMap<Option<String>, Vec<String>>,
    /// Pagination to apply; `None` when the request does not paginate.
    pub pagination: Option<ResolvedPagination>,
}

impl<Ctx> ResolvedQueryPlan<Ctx> {
    /// Returns includes that are at root level (single segment, e.g. `"posts"`).
    pub fn includes_root(&self) -> Vec<&IncludePath> {
        self.includes
            .iter()
            .filter(|path| path.segments().len() == 1)
            .collect()
    }

    /// Returns includes at a specific depth (number of relation segments).
    /// Depth 1 returns `["posts"]`, depth 2 returns `["posts", "comments"]`.
    pub fn includes_by_depth(&self, depth: usize) -> Vec<&IncludePath> {
        self.includes
            .iter()
            .filter(|path| path.segments().len() == depth)
            .collect()
    }

    /// Returns the fields selected for `resource` (as registered with `allow_fields`).
    pub fn fields_for_resource(&self, resource: &str) -> Option<&Vec<String>> {
        self.fields.get(&Some(resource.to_string()))
    }

    /// Returns the fields selected for the root resource (via `allow_root_fields`).
    pub fn root_fields(&self) -> Option<&Vec<String>> {
        self.fields.get(&None)
    }
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use std::collections::BTreeMap;
    use std::sync::Arc;

    use super::*;
    use crate::builder::{FilterHandler, QueryBuilder, SortHandler};
    use crate::error::QueryBuilderError;
    use crate::query_params::RawQueryParams;

    #[derive(Default)]
    struct FakeQuery {
        calls: Vec<String>,
    }

    struct RecordFilter;

    impl FilterHandler<FakeQuery> for RecordFilter {
        fn apply(
            &self,
            ctx: &mut FakeQuery,
            field: &str,
            values: &[String],
        ) -> Result<(), QueryBuilderError> {
            ctx.calls
                .push(format!("filter {field}={}", values.join("|")));
            Ok(())
        }
    }

    struct RecordSort;

    impl SortHandler<FakeQuery> for RecordSort {
        fn apply(&self, ctx: &mut FakeQuery, field: &str, direction: SortDirection) {
            ctx.calls.push(format!("sort {field} {direction:?}"));
        }
    }

    #[test]
    fn applied_sort_exposes_field_and_direction() {
        let sort = AppliedSort::<FakeQuery> {
            field: "created_at".into(),
            direction: SortDirection::Desc,
            handler: None,
        };
        assert_eq!(sort.field, "created_at");
        assert_eq!(sort.direction, SortDirection::Desc);
        assert!(sort.handler.is_none());
    }

    #[test]
    fn custom_sort_handler_receives_field_and_direction() {
        let sort = AppliedSort {
            field: "name".into(),
            direction: SortDirection::Asc,
            handler: Some(Arc::new(RecordSort)),
        };
        let mut ctx = FakeQuery::default();
        if let Some(handler) = &sort.handler {
            handler.apply(&mut ctx, &sort.field, sort.direction);
        }
        assert_eq!(ctx.calls, ["sort name Asc"]);
    }

    #[test]
    fn include_path_keeps_segments_in_order() {
        let path = IncludePath::new(vec!["posts".into(), "comments".into()]);
        assert_eq!(path.segments(), ["posts", "comments"]);
    }

    #[test]
    fn filter_operator_renders_its_sql_symbol() {
        assert_eq!(FilterOperator::Equal.to_string(), "=");
        assert_eq!(FilterOperator::NotEqual.to_string(), "<>");
        assert_eq!(FilterOperator::LessThan.to_string(), "<");
        assert_eq!(FilterOperator::LessThanOrEqual.to_string(), "<=");
        assert_eq!(FilterOperator::GreaterThan.to_string(), ">");
        assert_eq!(FilterOperator::GreaterThanOrEqual.to_string(), ">=");
    }

    #[test]
    fn applied_filter_reports_its_comparison_operator() {
        let filter = AppliedFilter::<FakeQuery> {
            field: "salary".into(),
            relation: None,
            mode: FilterMode::Operator {
                operator: FilterOperator::GreaterThanOrEqual,
            },
            values: vec!["300".into()],
        };
        assert_eq!(filter.operator(), Some(FilterOperator::GreaterThanOrEqual));
    }

    #[test]
    fn applied_filter_exposes_field_mode_and_values() {
        let filter = AppliedFilter::<FakeQuery> {
            field: "status".into(),
            relation: None,
            mode: FilterMode::Exact,
            values: vec!["active".into(), "pending".into()],
        };
        assert_eq!(filter.field, "status");
        assert!(matches!(filter.mode, FilterMode::Exact));
        assert_eq!(filter.values, ["active", "pending"]);
    }

    #[test]
    fn custom_filter_mode_applies_the_handler_to_the_context() {
        let filter = AppliedFilter {
            field: "status".into(),
            relation: None,
            mode: FilterMode::Custom(Arc::new(RecordFilter)),
            values: vec!["active".into(), "pending".into()],
        };
        let mut ctx = FakeQuery::default();
        let FilterMode::Custom(handler) = &filter.mode else {
            panic!("expected a custom filter mode");
        };
        handler
            .apply(&mut ctx, &filter.field, &filter.values)
            .unwrap();
        assert_eq!(ctx.calls, ["filter status=active|pending"]);
    }

    #[test]
    fn resolved_query_plan_groups_every_section() {
        let plan = ResolvedQueryPlan::<FakeQuery> {
            filters: vec![AppliedFilter {
                field: "status".into(),
                relation: None,
                mode: FilterMode::Partial,
                values: vec!["act".into()],
            }],
            groups: Vec::new(),
            sorts: vec![AppliedSort {
                field: "name".into(),
                direction: SortDirection::Asc,
                handler: None,
            }],
            includes: vec![IncludePath::new(vec!["roles".into()])],
            fields: BTreeMap::from([
                (None, vec!["id".into(), "name".into()]),
                (Some("posts".into()), vec!["title".into()]),
            ]),
            pagination: None,
        };
        assert_eq!(plan.filters.len(), 1);
        assert!(matches!(plan.filters[0].mode, FilterMode::Partial));
        assert_eq!(plan.sorts[0].field, "name");
        assert_eq!(plan.includes[0].segments(), ["roles"]);
        assert_eq!(plan.fields[&None], ["id", "name"]);
        assert_eq!(plan.fields[&Some("posts".to_string())], ["title"]);
    }

    #[test]
    fn resolved_pagination_reports_page_size_and_offset() {
        let first = ResolvedPagination {
            page: 1,
            per_page: 20,
        };
        assert_eq!(first.offset(), 0);

        let third = ResolvedPagination {
            page: 3,
            per_page: 20,
        };
        assert_eq!(third.offset(), 40);
    }

    #[test]
    fn resolves_nested_includes_and_fields_for_each_resource() {
        let raw = RawQueryParams::parse(
            "include=author,author.posts&fields=id,name&fields[author]=id,name&fields[author.posts]=id,title",
        )
        .unwrap();
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_include("author")
            .allow_include("author.posts")
            .allow_root_fields(["id", "name"])
            .allow_fields("author", ["id", "name"])
            .allow_fields("author.posts", ["id", "title"])
            .resolve(&raw)
            .unwrap();

        assert_eq!(plan.includes_root().first().unwrap().segments(), ["author"]);
        assert_eq!(
            plan.includes_by_depth(2).first().unwrap().segments(),
            ["author", "posts"]
        );
        assert_eq!(
            plan.root_fields().unwrap(),
            &["id".to_string(), "name".to_string()]
        );
        assert_eq!(
            plan.fields_for_resource("author").unwrap(),
            &["id".to_string(), "name".to_string()]
        );
        assert_eq!(
            plan.fields_for_resource("author.posts").unwrap(),
            &["id".to_string(), "title".to_string()]
        );
        assert!(plan.fields_for_resource("posts").is_none());
    }

    #[test]
    fn duplicate_includes_and_fields_keep_first_occurrence_order() {
        let raw = RawQueryParams::parse(
            "include=author,author,author.posts,author.posts&fields=id,name,id&fields[author]=id,name,id",
        )
        .unwrap();
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_include("author")
            .allow_include("author.posts")
            .allow_root_fields(["id", "name"])
            .allow_fields("author", ["id", "name"])
            .resolve(&raw)
            .unwrap();

        assert_eq!(plan.includes.len(), 2);
        assert_eq!(plan.includes[0].segments(), ["author"]);
        assert_eq!(plan.includes[1].segments(), ["author", "posts"]);
        assert_eq!(plan.includes_root().len(), 1);
        assert_eq!(plan.includes_by_depth(2).len(), 1);
        assert_eq!(
            plan.root_fields().unwrap(),
            &["id".to_string(), "name".to_string()]
        );
        assert_eq!(
            plan.fields_for_resource("author").unwrap(),
            &["id".to_string(), "name".to_string()]
        );
    }

    #[test]
    fn include_path_carries_its_kind() {
        let relation = IncludePath::new(vec!["posts".into()]);
        assert_eq!(relation.segments(), ["posts"]);
        assert_eq!(relation.kind(), IncludeKind::Relation);

        let count = IncludePath::with_kind(vec!["comments".into()], IncludeKind::Count);
        assert_eq!(count.segments(), ["comments"]);
        assert_eq!(count.kind(), IncludeKind::Count);
    }

    #[test]
    fn filter_mode_clone_keeps_the_mode() {
        assert!(matches!(
            FilterMode::<FakeQuery>::Exact.clone(),
            FilterMode::Exact
        ));
        assert!(matches!(
            FilterMode::<FakeQuery>::Partial.clone(),
            FilterMode::Partial
        ));
        assert!(matches!(
            FilterMode::<FakeQuery>::Operator {
                operator: FilterOperator::NotEqual
            }
            .clone(),
            FilterMode::Operator { operator } if operator == FilterOperator::NotEqual
        ));
        assert!(matches!(
            FilterMode::<FakeQuery>::Custom(Arc::new(RecordFilter)).clone(),
            FilterMode::Custom(_)
        ));
    }
}
