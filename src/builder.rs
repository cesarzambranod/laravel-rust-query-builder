//! Allowlists, handlers, and the query builder.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::error::QueryBuilderError;
use crate::plan::{
    AppliedFilter, AppliedSort, FilterMode, IncludePath, MAX_PAGINATION_VALUE, ResolvedPagination,
    ResolvedQueryPlan, SortDirection,
};
use crate::query_params::RawQueryParams;

/// Validates the values of one filter and applies it to `Ctx`.
///
/// Implement [`Self::validate`] to reject bad values during resolve (before any `ctx` mutation).
/// [`Self::apply`] then performs the mutation. If you only implement `apply`, validation happens
/// at apply time and a mid-way failure may leave `ctx` partially modified (D-4) — discard `ctx`.
pub trait FilterHandler<Ctx>: Send + Sync {
    /// Validates raw values before plan application. Default: accept.
    fn validate(&self, _field: &str, _values: &[String]) -> Result<(), QueryBuilderError> {
        Ok(())
    }

    /// Applies the filter named `field` with the raw `values` from the query string.
    fn apply(&self, ctx: &mut Ctx, field: &str, values: &[String])
    -> Result<(), QueryBuilderError>;
}

/// Applies one sort to `Ctx`.
pub trait SortHandler<Ctx>: Send + Sync {
    /// Sorts by `field` in `direction`.
    fn apply(&self, ctx: &mut Ctx, field: &str, direction: SortDirection);
}

#[derive(Clone)]
enum AllowedSort<Ctx> {
    Column,
    Custom(Arc<dyn SortHandler<Ctx>>),
}

/// Validates [`RawQueryParams`] against allowlists and produces a [`ResolvedQueryPlan`].
pub struct QueryBuilder<Ctx> {
    allowed_filters: BTreeMap<String, FilterMode<Ctx>>,
    allowed_sorts: BTreeMap<String, AllowedSort<Ctx>>,
    allowed_includes: BTreeSet<Vec<String>>,
    allowed_fields: BTreeMap<Option<String>, BTreeSet<String>>,
    default_sorts: Vec<String>,
    pagination_enabled: bool,
    default_page_size: Option<usize>,
    max_page_size: Option<usize>,
}

impl<Ctx> Default for QueryBuilder<Ctx> {
    fn default() -> Self {
        Self::new()
    }
}

impl<Ctx> QueryBuilder<Ctx> {
    /// Creates an empty builder. Nothing is allowed until explicitly registered.
    pub fn new() -> Self {
        Self {
            allowed_filters: BTreeMap::new(),
            allowed_sorts: BTreeMap::new(),
            allowed_includes: BTreeSet::new(),
            allowed_fields: BTreeMap::new(),
            default_sorts: Vec::new(),
            pagination_enabled: false,
            default_page_size: None,
            max_page_size: None,
        }
    }

    /// Allows an exact-match filter.
    pub fn allow_filter(mut self, name: impl Into<String>) -> Self {
        self.allowed_filters.insert(name.into(), FilterMode::Exact);
        self
    }

    /// Allows a partial-match filter. The integration builds the matching pattern.
    pub fn allow_partial_filter(mut self, name: impl Into<String>) -> Self {
        self.allowed_filters
            .insert(name.into(), FilterMode::Partial);
        self
    }

    /// Allows a filter handled by custom code.
    pub fn allow_custom_filter(
        mut self,
        name: impl Into<String>,
        handler: impl FilterHandler<Ctx> + 'static,
    ) -> Self {
        self.allowed_filters
            .insert(name.into(), FilterMode::Custom(Arc::new(handler)));
        self
    }

    /// Allows sorting by a column.
    pub fn allow_sort(mut self, name: impl Into<String>) -> Self {
        self.allowed_sorts.insert(name.into(), AllowedSort::Column);
        self
    }

    /// Allows sorting handled by custom code.
    pub fn allow_custom_sort(
        mut self,
        name: impl Into<String>,
        handler: impl SortHandler<Ctx> + 'static,
    ) -> Self {
        self.allowed_sorts
            .insert(name.into(), AllowedSort::Custom(Arc::new(handler)));
        self
    }

    /// Allows an include path such as `posts.comments`.
    pub fn allow_include(mut self, path: impl Into<String>) -> Self {
        let path = path.into();
        if let Ok(segments) = split_include_path(&path) {
            self.allowed_includes.insert(segments);
        }
        self
    }

    /// Allows selectable fields for a named resource.
    pub fn allow_fields<I, S>(mut self, resource: impl Into<String>, fields: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let set = self
            .allowed_fields
            .entry(Some(resource.into()))
            .or_default();
        set.extend(fields.into_iter().map(Into::into));
        self
    }

    /// Allows selectable fields for the root resource (`fields=id,name`).
    pub fn allow_root_fields<I, S>(mut self, fields: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let set = self.allowed_fields.entry(None).or_default();
        set.extend(fields.into_iter().map(Into::into));
        self
    }

    /// Sets the default sort used when the query string has no `sort`.
    ///
    /// The format is the same as the `sort` parameter: `name` for ascending, `-name` for
    /// descending. Multiple sorts may be comma-separated.
    pub fn default_sort(mut self, sort: impl Into<String>) -> Self {
        let sort = sort.into();
        self.default_sorts = sort
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        self
    }

    /// Enables `page[number]`/`page[size]`; pagination is denied by default.
    pub fn allow_pagination(mut self) -> Self {
        self.pagination_enabled = true;
        self
    }

    /// Sets the page size used when `page[size]` is omitted, and enables pagination.
    ///
    /// A size of `0` is ignored because page sizes must be positive.
    pub fn default_page_size(mut self, size: usize) -> Self {
        self.default_page_size = (size > 0).then_some(size);
        self.pagination_enabled = true;
        self
    }

    /// Caps `page[size]`, and enables pagination.
    pub fn max_page_size(mut self, size: usize) -> Self {
        self.max_page_size = Some(size);
        self.pagination_enabled = true;
        self
    }

    /// Validates raw params against the allowlists and returns a plan.
    pub fn resolve(
        &self,
        params: &RawQueryParams,
    ) -> Result<ResolvedQueryPlan<Ctx>, QueryBuilderError> {
        let filters = self.resolve_filters(params)?;
        let sorts = self.resolve_sorts(params)?;
        let includes = self.resolve_includes(params)?;
        let fields = self.resolve_fields(params)?;
        let pagination = self.resolve_pagination(params)?;
        Ok(ResolvedQueryPlan {
            filters,
            sorts,
            includes,
            fields,
            pagination,
        })
    }

    /// Parses and validates a raw query string.
    pub fn resolve_str(&self, input: &str) -> Result<ResolvedQueryPlan<Ctx>, QueryBuilderError> {
        let params = RawQueryParams::parse(input)?;
        self.resolve(&params)
    }

    /// Parses and validates key/value pairs (e.g. framework query param maps).
    pub fn resolve_pairs<I, K, V>(
        &self,
        pairs: I,
    ) -> Result<ResolvedQueryPlan<Ctx>, QueryBuilderError>
    where
        I: IntoIterator<Item = (K, V)>,
        K: AsRef<str>,
        V: AsRef<str>,
    {
        let params = RawQueryParams::from_pairs(pairs)?;
        self.resolve(&params)
    }

    /// Applies only custom handlers from the plan to `ctx`.
    ///
    /// Exact/partial filters and column sorts are data for the integration/adapter to apply.
    /// On `Err`, `ctx` may be partially modified if a custom handler fails mid-way (D-4). Discard
    /// `ctx` in that case.
    pub fn apply_custom_handlers(
        &self,
        ctx: &mut Ctx,
        plan: &ResolvedQueryPlan<Ctx>,
    ) -> Result<(), QueryBuilderError> {
        for filter in &plan.filters {
            if let FilterMode::Custom(handler) = &filter.mode {
                handler.apply(ctx, &filter.field, &filter.values)?;
            }
        }
        for sort in &plan.sorts {
            if let Some(handler) = &sort.handler {
                handler.apply(ctx, &sort.field, sort.direction);
            }
        }
        Ok(())
    }

    fn resolve_filters(
        &self,
        params: &RawQueryParams,
    ) -> Result<Vec<AppliedFilter<Ctx>>, QueryBuilderError> {
        let mut out = Vec::with_capacity(params.filters.len());
        for (name, values) in &params.filters {
            let mode = self
                .allowed_filters
                .get(name)
                .ok_or_else(|| QueryBuilderError::DisallowedFilter(name.clone()))?
                .clone();
            if let FilterMode::Custom(handler) = &mode {
                handler.validate(name, values)?;
            }
            out.push(AppliedFilter {
                field: name.clone(),
                mode,
                values: values.clone(),
            });
        }
        Ok(out)
    }

    fn resolve_sorts(
        &self,
        params: &RawQueryParams,
    ) -> Result<Vec<AppliedSort<Ctx>>, QueryBuilderError> {
        let requested: Vec<String> = if params.sorts.is_empty() {
            self.default_sorts.clone()
        } else {
            params.sorts.clone()
        };

        let mut out = Vec::with_capacity(requested.len());
        for raw in &requested {
            if raw.starts_with("--") {
                return Err(QueryBuilderError::DisallowedSort(raw.clone()));
            }
            let (direction, name) = parse_sort(raw);
            if name.is_empty() {
                return Err(QueryBuilderError::DisallowedSort(raw.clone()));
            }
            let allowed = self
                .allowed_sorts
                .get(name)
                .ok_or_else(|| QueryBuilderError::DisallowedSort(name.to_owned()))?;
            let handler = match allowed {
                AllowedSort::Column => None,
                AllowedSort::Custom(handler) => Some(Arc::clone(handler)),
            };
            out.push(AppliedSort {
                field: name.to_owned(),
                direction,
                handler,
            });
        }
        Ok(out)
    }

    fn resolve_includes(
        &self,
        params: &RawQueryParams,
    ) -> Result<Vec<IncludePath>, QueryBuilderError> {
        let mut out = Vec::with_capacity(params.includes.len());
        let mut seen = BTreeSet::new();
        for raw in &params.includes {
            let segments = split_include_path(raw).map_err(|_| {
                QueryBuilderError::MalformedQuery(format!(
                    "include `{raw}` contains an empty path segment"
                ))
            })?;
            if !self.allowed_includes.contains(&segments) {
                return Err(QueryBuilderError::DisallowedInclude(raw.clone()));
            }
            if seen.insert(segments.clone()) {
                out.push(IncludePath::new(segments));
            }
        }
        Ok(out)
    }

    fn resolve_pagination(
        &self,
        params: &RawQueryParams,
    ) -> Result<Option<ResolvedPagination>, QueryBuilderError> {
        let default_page_size = self.effective_default_page_size();
        let Some(request) = params.page else {
            return match default_page_size {
                None => Ok(None),
                Some(per_page) => Ok(Some(self.validate_pagination(1, per_page)?)),
            };
        };
        if !self.pagination_enabled {
            return Err(QueryBuilderError::DisallowedPagination);
        }

        let page = request.number.unwrap_or(1);
        let per_page = match request.size {
            Some(size) => {
                if let Some(max) = self.max_page_size
                    && size > max
                {
                    return Err(QueryBuilderError::InvalidPaginationValue {
                        parameter: "page[size]".into(),
                        value: size.to_string(),
                        reason: format!("exceeds the maximum page size of {max}"),
                    });
                }
                size
            }
            None => match default_page_size {
                Some(size) => size,
                None => {
                    return Err(QueryBuilderError::InvalidPaginationValue {
                        parameter: "page[size]".into(),
                        value: String::new(),
                        reason: "requires page[size] or a default page size".into(),
                    });
                }
            },
        };
        Ok(Some(self.validate_pagination(page, per_page)?))
    }

    /// The default page size, capped by `max_page_size` when both are configured.
    ///
    /// `max_page_size` bounds client-supplied sizes; a server-side default above it must not
    /// turn every paginated request into an error, so the effective default is the smaller of the
    /// two.
    fn effective_default_page_size(&self) -> Option<usize> {
        self.default_page_size.map(|size| match self.max_page_size {
            Some(max) => size.min(max),
            None => size,
        })
    }

    /// Rejects a pagination that no SQL engine could apply as a `LIMIT`/`OFFSET`.
    fn validate_pagination(
        &self,
        page: usize,
        per_page: usize,
    ) -> Result<ResolvedPagination, QueryBuilderError> {
        if per_page > MAX_PAGINATION_VALUE {
            return Err(QueryBuilderError::InvalidPaginationValue {
                parameter: "page[size]".into(),
                value: per_page.to_string(),
                reason: format!("exceeds the supported range of {MAX_PAGINATION_VALUE}"),
            });
        }
        let offset = page.saturating_sub(1).saturating_mul(per_page);
        if offset > MAX_PAGINATION_VALUE {
            return Err(QueryBuilderError::InvalidPaginationValue {
                parameter: "page[number]".into(),
                value: page.to_string(),
                reason: format!(
                    "the resulting offset exceeds the supported range of {MAX_PAGINATION_VALUE}"
                ),
            });
        }
        Ok(ResolvedPagination { page, per_page })
    }

    fn resolve_fields(
        &self,
        params: &RawQueryParams,
    ) -> Result<BTreeMap<Option<String>, Vec<String>>, QueryBuilderError> {
        let mut out = BTreeMap::new();
        for (resource, names) in &params.fields {
            let allowed = self.allowed_fields.get(resource);
            let mut selected = Vec::with_capacity(names.len());
            let mut seen = BTreeSet::new();
            for name in names {
                let is_allowed = allowed.is_some_and(|set| set.contains(name));
                if !is_allowed {
                    return Err(QueryBuilderError::DisallowedField {
                        field: name.clone(),
                        resource: resource.clone(),
                    });
                }
                if seen.insert(name.clone()) {
                    selected.push(name.clone());
                }
            }
            out.insert(resource.clone(), selected);
        }
        Ok(out)
    }
}

impl<Ctx> Clone for FilterMode<Ctx> {
    fn clone(&self) -> Self {
        match self {
            Self::Exact => Self::Exact,
            Self::Partial => Self::Partial,
            Self::Custom(handler) => Self::Custom(Arc::clone(handler)),
        }
    }
}

fn parse_sort(raw: &str) -> (SortDirection, &str) {
    if let Some(name) = raw.strip_prefix('-') {
        (SortDirection::Desc, name)
    } else {
        (SortDirection::Asc, raw)
    }
}

fn split_include_path(path: &str) -> Result<Vec<String>, ()> {
    if path.is_empty() {
        return Err(());
    }

    let segments: Vec<String> = path.split('.').map(str::to_owned).collect();
    if segments.iter().any(|segment| segment.is_empty()) {
        return Err(());
    }
    Ok(segments)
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
    use crate::plan::{FilterMode, ResolvedPagination, SortDirection};
    use crate::query_params::RawQueryParams;

    #[derive(Default)]
    struct FakeQuery {
        calls: Vec<String>,
    }

    struct AgeFilter;
    impl FilterHandler<FakeQuery> for AgeFilter {
        fn apply(
            &self,
            ctx: &mut FakeQuery,
            field: &str,
            values: &[String],
        ) -> Result<(), QueryBuilderError> {
            for value in values {
                let n: i32 = value
                    .parse()
                    .map_err(|_| QueryBuilderError::InvalidFilterValue {
                        filter: field.to_owned(),
                        value: value.clone(),
                        reason: "expected an integer".into(),
                    })?;
                ctx.calls.push(format!("{field}={n}"));
            }
            Ok(())
        }
    }

    struct DistanceSort;
    impl SortHandler<FakeQuery> for DistanceSort {
        fn apply(&self, ctx: &mut FakeQuery, field: &str, direction: SortDirection) {
            ctx.calls.push(format!("{field}:{direction:?}"));
        }
    }

    fn params(input: &str) -> RawQueryParams {
        RawQueryParams::parse(input).unwrap()
    }

    // RF-02.1
    #[test]
    fn rejects_disallowed_filter() {
        let err = QueryBuilder::<FakeQuery>::new()
            .allow_filter("status")
            .resolve(&params("filter[role]=admin"))
            .err()
            .unwrap();
        assert_eq!(err, QueryBuilderError::DisallowedFilter("role".into()));
    }

    // RF-02.2
    #[test]
    fn rejects_disallowed_sort_without_minus() {
        let err = QueryBuilder::<FakeQuery>::new()
            .allow_sort("name")
            .resolve(&params("sort=-created_at"))
            .err()
            .unwrap();
        assert_eq!(err, QueryBuilderError::DisallowedSort("created_at".into()));
    }

    // RF-02.3
    #[test]
    fn rejects_disallowed_include() {
        let err = QueryBuilder::<FakeQuery>::new()
            .allow_include("roles")
            .resolve(&params("include=roles,posts.comments"))
            .err()
            .unwrap();
        assert_eq!(
            err,
            QueryBuilderError::DisallowedInclude("posts.comments".into())
        );
    }

    // RF-02.4
    #[test]
    fn rejects_disallowed_field() {
        let err = QueryBuilder::<FakeQuery>::new()
            .allow_fields("posts", ["id", "title"])
            .resolve(&params("fields[posts]=id,body"))
            .err()
            .unwrap();
        assert_eq!(
            err,
            QueryBuilderError::DisallowedField {
                field: "body".into(),
                resource: Some("posts".into()),
            }
        );
    }

    // RF-02.5 plan contains only allowed identifiers (verified by successful resolve)
    #[test]
    fn plan_contains_only_allowed_identifiers() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_filter("status")
            .allow_sort("name")
            .allow_include("roles")
            .allow_root_fields(["id", "name"])
            .resolve(&params(
                "filter[status]=active&sort=-name&include=roles&fields=id,name",
            ))
            .unwrap();
        assert_eq!(plan.filters.len(), 1);
        assert_eq!(plan.filters[0].field, "status");
        assert_eq!(plan.sorts[0].field, "name");
        assert_eq!(plan.includes[0].segments(), ["roles"]);
        assert_eq!(plan.fields[&None], ["id", "name"]);
    }

    // RF-01.5 default sort
    #[test]
    fn applies_default_sort_when_absent() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_sort("name")
            .allow_sort("created_at")
            .default_sort("-created_at,name")
            .resolve(&params(""))
            .unwrap();
        assert_eq!(plan.sorts.len(), 2);
        assert_eq!(plan.sorts[0].field, "created_at");
        assert_eq!(plan.sorts[0].direction, SortDirection::Desc);
        assert_eq!(plan.sorts[1].field, "name");
        assert_eq!(plan.sorts[1].direction, SortDirection::Asc);
    }

    #[test]
    fn explicit_sort_ignores_default() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_sort("name")
            .allow_sort("created_at")
            .default_sort("-created_at")
            .resolve(&params("sort=name"))
            .unwrap();
        assert_eq!(plan.sorts.len(), 1);
        assert_eq!(plan.sorts[0].field, "name");
        assert_eq!(plan.sorts[0].direction, SortDirection::Asc);
    }

    // RF-03.1
    #[test]
    fn exact_filter_keeps_values() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_filter("status")
            .resolve(&params("filter[status]=active,pending"))
            .unwrap();
        assert!(matches!(plan.filters[0].mode, FilterMode::Exact));
        assert_eq!(plan.filters[0].values, ["active", "pending"]);
    }

    // RF-03.2
    #[test]
    fn partial_filter_keeps_values_for_adapter() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_partial_filter("name")
            .resolve(&params("filter[name]=jo"))
            .unwrap();
        assert!(matches!(plan.filters[0].mode, FilterMode::Partial));
        assert_eq!(plan.filters[0].values, ["jo"]);
    }

    // RF-03.3 / RF-03.5
    #[test]
    fn custom_filter_handler_validates_values() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_custom_filter("age", AgeFilter)
            .resolve(&params("filter[age]=21"))
            .unwrap();
        let mut ctx = FakeQuery::default();
        let FilterMode::Custom(handler) = &plan.filters[0].mode else {
            panic!("expected custom filter");
        };
        handler
            .apply(&mut ctx, &plan.filters[0].field, &plan.filters[0].values)
            .unwrap();
        assert_eq!(ctx.calls, ["age=21"]);
    }

    #[test]
    fn custom_filter_handler_rejects_invalid_value() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_custom_filter("age", AgeFilter)
            .resolve(&params("filter[age]=abc"))
            .unwrap();
        let mut ctx = FakeQuery::default();
        let FilterMode::Custom(handler) = &plan.filters[0].mode else {
            panic!("expected custom filter");
        };
        let err = handler
            .apply(&mut ctx, &plan.filters[0].field, &plan.filters[0].values)
            .err()
            .unwrap();
        assert_eq!(
            err,
            QueryBuilderError::InvalidFilterValue {
                filter: "age".into(),
                value: "abc".into(),
                reason: "expected an integer".into(),
            }
        );
        assert!(ctx.calls.is_empty());
    }

    // RF-03.4
    #[test]
    fn custom_sort_handler_receives_direction() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_custom_sort("distance", DistanceSort)
            .resolve(&params("sort=-distance"))
            .unwrap();
        let mut ctx = FakeQuery::default();
        let handler = plan.sorts[0].handler.as_ref().unwrap();
        handler.apply(&mut ctx, &plan.sorts[0].field, plan.sorts[0].direction);
        assert_eq!(ctx.calls, ["distance:Desc"]);
    }

    // RF-03.6 deterministic filter order by key
    #[test]
    fn filters_are_applied_in_key_order() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_filter("status")
            .allow_filter("age")
            .allow_filter("name")
            .resolve(&params(
                "filter[status]=active&filter[age]=1&filter[name]=jo",
            ))
            .unwrap();
        let names: Vec<&str> = plan.filters.iter().map(|f| f.field.as_str()).collect();
        assert_eq!(names, ["age", "name", "status"]);
    }

    #[test]
    fn sorts_preserve_request_order() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_sort("name")
            .allow_sort("created_at")
            .resolve(&params("sort=-created_at,name"))
            .unwrap();
        let names: Vec<&str> = plan.sorts.iter().map(|s| s.field.as_str()).collect();
        assert_eq!(names, ["created_at", "name"]);
    }

    // RF-02.3 exact include match (no implicit parent)
    #[test]
    fn include_match_is_exact() {
        let err = QueryBuilder::<FakeQuery>::new()
            .allow_include("posts.comments")
            .resolve(&params("include=posts"))
            .err()
            .unwrap();
        assert_eq!(err, QueryBuilderError::DisallowedInclude("posts".into()));
    }

    #[test]
    fn malformed_include_paths_are_rejected_without_normalization() {
        for input in [
            "include=posts..comments",
            "include=.posts",
            "include=posts.",
        ] {
            let err = QueryBuilder::<FakeQuery>::new()
                .allow_include("posts.comments")
                .resolve(&params(input))
                .err()
                .unwrap();
            assert!(matches!(err, QueryBuilderError::MalformedQuery(_)));
        }
    }

    #[test]
    fn reject_sort_with_multiple_minus_prefixes() {
        let err = QueryBuilder::<FakeQuery>::new()
            .allow_sort("-name")
            .resolve(&params("sort=--name"))
            .err()
            .unwrap();
        assert_eq!(err, QueryBuilderError::DisallowedSort("--name".into()));
    }

    #[test]
    fn unknown_top_level_params_are_ignored_by_builder() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_filter("status")
            .resolve(&params("limit=10&offset=5&filter[status]=active"))
            .unwrap();
        assert_eq!(plan.filters.len(), 1);
    }

    #[test]
    fn root_fields_are_allowed_separately() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_root_fields(["id", "name"])
            .resolve(&params("fields=id,name"))
            .unwrap();
        assert_eq!(plan.fields[&None], ["id", "name"]);
    }

    #[test]
    fn disallowed_root_field_is_rejected() {
        let err = QueryBuilder::<FakeQuery>::new()
            .allow_root_fields(["id"])
            .resolve(&params("fields=id,email"))
            .err()
            .unwrap();
        assert_eq!(
            err,
            QueryBuilderError::DisallowedField {
                field: "email".into(),
                resource: None,
            }
        );
    }

    #[test]
    fn malformed_query_bubbles_up() {
        let err = match RawQueryParams::parse("filter=status") {
            Ok(_) => panic!("expected malformed"),
            Err(e) => e,
        };
        assert!(matches!(err, QueryBuilderError::MalformedQuery(_)));
    }

    #[test]
    fn resolve_str_and_pairs() {
        let builder = QueryBuilder::<FakeQuery>::new()
            .allow_filter("status")
            .allow_sort("id")
            .allow_root_fields(["id"]);
        let a = builder
            .resolve_str("filter[status]=active&sort=-id&fields=id")
            .unwrap();
        let b = builder
            .resolve_pairs([
                ("filter[status]", "active"),
                ("sort", "-id"),
                ("fields", "id"),
            ])
            .unwrap();
        assert_eq!(a.filters[0].field, b.filters[0].field);
        assert_eq!(a.sorts[0].field, b.sorts[0].field);
        assert_eq!(a.fields, b.fields);
    }

    #[test]
    fn apply_custom_handlers_runs_only_handlers() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_custom_filter("age", AgeFilter)
            .allow_sort("name")
            .resolve(&params("filter[age]=21&sort=name"))
            .unwrap();
        let mut ctx = FakeQuery::default();
        QueryBuilder::<FakeQuery>::new()
            .apply_custom_handlers(&mut ctx, &plan)
            .unwrap();
        assert_eq!(ctx.calls, ["age=21"]);
    }

    #[test]
    fn pagination_is_denied_by_default() {
        let err = QueryBuilder::<FakeQuery>::new()
            .resolve(&params("page[number]=2&page[size]=10"))
            .err()
            .unwrap();
        assert_eq!(err, QueryBuilderError::DisallowedPagination);
    }

    #[test]
    fn resolves_page_number_and_size() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_pagination()
            .resolve(&params("page[number]=2&page[size]=15"))
            .unwrap();
        let pagination = plan.pagination.unwrap();
        assert_eq!(pagination.page, 2);
        assert_eq!(pagination.per_page, 15);
        assert_eq!(pagination.offset(), 15);
    }

    #[test]
    fn page_defaults_to_one() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_pagination()
            .resolve(&params("page[size]=10"))
            .unwrap();
        let pagination = plan.pagination.unwrap();
        assert_eq!(pagination.page, 1);
        assert_eq!(pagination.per_page, 10);
        assert_eq!(pagination.offset(), 0);
    }

    #[test]
    fn size_defaults_from_the_builder() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_pagination()
            .default_page_size(25)
            .resolve(&params("page[number]=3"))
            .unwrap();
        let pagination = plan.pagination.unwrap();
        assert_eq!(pagination.page, 3);
        assert_eq!(pagination.per_page, 25);
        assert_eq!(pagination.offset(), 50);
    }

    #[test]
    fn default_page_size_applies_without_page_parameters() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .default_page_size(25)
            .resolve(&params(""))
            .unwrap();
        let pagination = plan.pagination.unwrap();
        assert_eq!(pagination.page, 1);
        assert_eq!(pagination.per_page, 25);
    }

    #[test]
    fn no_page_parameters_and_no_default_leave_pagination_unset() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_pagination()
            .resolve(&params(""))
            .unwrap();
        assert!(plan.pagination.is_none());
    }

    #[test]
    fn pagination_configuration_enables_pagination() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .max_page_size(20)
            .resolve(&params("page[size]=20"))
            .unwrap();
        assert_eq!(plan.pagination.unwrap().per_page, 20);
    }

    #[test]
    fn rejects_page_size_above_the_maximum() {
        let err = QueryBuilder::<FakeQuery>::new()
            .allow_pagination()
            .max_page_size(50)
            .resolve(&params("page[size]=51"))
            .err()
            .unwrap();
        assert_eq!(
            err,
            QueryBuilderError::InvalidPaginationValue {
                parameter: "page[size]".into(),
                value: "51".into(),
                reason: "exceeds the maximum page size of 50".into(),
            }
        );
    }

    #[test]
    fn accepts_page_size_at_the_maximum() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_pagination()
            .max_page_size(50)
            .resolve(&params("page[size]=50"))
            .unwrap();
        assert_eq!(plan.pagination.unwrap().per_page, 50);
    }

    #[test]
    fn page_number_without_size_or_default_is_rejected() {
        let err = QueryBuilder::<FakeQuery>::new()
            .allow_pagination()
            .resolve(&params("page[number]=2"))
            .err()
            .unwrap();
        assert!(matches!(
            err,
            QueryBuilderError::InvalidPaginationValue { parameter, .. }
                if parameter == "page[size]"
        ));
    }

    #[test]
    fn offset_saturates_instead_of_overflowing() {
        let max = usize::MAX;
        let pagination = ResolvedPagination {
            page: max,
            per_page: max,
        };
        assert_eq!(pagination.offset(), usize::MAX);
    }

    #[test]
    fn rejects_page_numbers_beyond_the_representable_range() {
        let err = QueryBuilder::<FakeQuery>::new()
            .allow_pagination()
            .resolve(&params("page[number]=9223372036854775807&page[size]=2"))
            .err()
            .unwrap();
        assert!(matches!(
            err,
            QueryBuilderError::InvalidPaginationValue { parameter, .. }
                if parameter == "page[number]"
        ));
    }

    #[test]
    fn rejects_page_sizes_beyond_the_representable_range() {
        let err = QueryBuilder::<FakeQuery>::new()
            .allow_pagination()
            .resolve(&params("page[size]=9223372036854775808"))
            .err()
            .unwrap();
        assert!(matches!(
            err,
            QueryBuilderError::InvalidPaginationValue { parameter, .. }
                if parameter == "page[size]"
        ));
    }

    #[test]
    fn default_page_size_above_the_maximum_is_capped() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .default_page_size(100)
            .max_page_size(50)
            .resolve(&params("page[number]=2"))
            .unwrap();
        let pagination = plan.pagination.unwrap();
        assert_eq!(pagination.per_page, 50);
        assert_eq!(pagination.offset(), 50);
    }

    #[test]
    fn default_page_size_above_the_maximum_is_capped_without_page_parameters() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .default_page_size(100)
            .max_page_size(50)
            .resolve(&params(""))
            .unwrap();
        assert_eq!(plan.pagination.unwrap().per_page, 50);
    }

    #[test]
    fn pagination_coexists_with_filters_and_sorts() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_filter("status")
            .allow_sort("id")
            .allow_pagination()
            .resolve(&params(
                "filter[status]=active&sort=-id&page[number]=2&page[size]=5",
            ))
            .unwrap();
        assert_eq!(plan.filters[0].field, "status");
        assert_eq!(plan.sorts[0].field, "id");
        assert_eq!(plan.pagination.unwrap().offset(), 5);
    }

    #[test]
    fn custom_filter_validate_runs_during_resolve_before_apply() {
        struct Validated;
        impl FilterHandler<FakeQuery> for Validated {
            fn validate(&self, field: &str, values: &[String]) -> Result<(), QueryBuilderError> {
                if values.iter().any(|v| v == "bad") {
                    return Err(QueryBuilderError::InvalidFilterValue {
                        filter: field.to_owned(),
                        value: "bad".into(),
                        reason: "nope".into(),
                    });
                }
                Ok(())
            }
            fn apply(
                &self,
                ctx: &mut FakeQuery,
                field: &str,
                values: &[String],
            ) -> Result<(), QueryBuilderError> {
                ctx.calls.push(format!("{field}={}", values.join(",")));
                Ok(())
            }
        }

        let builder = QueryBuilder::<FakeQuery>::new().allow_custom_filter("status", Validated);
        let err = builder
            .resolve(&params("filter[status]=bad"))
            .err()
            .unwrap();
        assert!(matches!(err, QueryBuilderError::InvalidFilterValue { .. }));

        let plan = builder.resolve(&params("filter[status]=ok")).unwrap();
        let mut ctx = FakeQuery::default();
        builder.apply_custom_handlers(&mut ctx, &plan).unwrap();
        assert_eq!(ctx.calls, ["status=ok"]);
    }
}
