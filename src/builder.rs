//! Allowlists, handlers, and the query builder.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::error::QueryBuilderError;
use crate::plan::{
    Aggregate, AppliedFilter, AppliedFilterGroup, AppliedSort, FilterConjunction,
    FilterGroupMember, FilterMatchMode, FilterMode, FilterOperator, IncludeKind, IncludePath,
    MAX_PAGINATION_VALUE, ResolvedPagination, ResolvedQueryPlan, SortDirection, TrashedMode,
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

/// A filter whose condition the application builds.
///
/// It is the counterpart of spatie/laravel-query-builder's `AllowedFilter::scope`: the
/// application registers the scope under a name and the handler decides what the values mean.
/// The handler receives the matching of the filter, so one handler can serve an exact and a
/// partial scope.
///
/// The handler never receives a client-supplied name: the name is the one the application
/// registered.
pub trait ScopeHandler<Ctx>: Send + Sync {
    /// Validates raw values before plan application. Default: accept.
    fn validate(&self, _field: &str, _values: &[String]) -> Result<(), QueryBuilderError> {
        Ok(())
    }

    /// Applies the scope named `field` with the raw `values` from the query string and the
    /// matching the filter was registered with.
    fn apply(
        &self,
        ctx: &mut Ctx,
        field: &str,
        values: &[String],
        mode: FilterMatchMode,
    ) -> Result<(), QueryBuilderError>;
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

/// A filter registered in the allowlist, with its optional default and ignored values.
struct AllowedFilter<Ctx> {
    mode: FilterMode<Ctx>,
    default: Option<String>,
    ignored: Vec<String>,
    /// The delimiter that splits the values of this filter; `None` uses the global one.
    delimiter: Option<char>,
    /// Whether the request must contain this filter.
    required: bool,
    /// Whether the filter is scoped to the relation its name carries.
    relation_scoped: bool,
    /// The internal name of the filter: the name the integration maps.
    alias: Option<String>,
    /// Whether the filter accepts an empty value.
    nullable: bool,
}

impl<Ctx> AllowedFilter<Ctx> {
    fn with_mode(mode: FilterMode<Ctx>) -> Self {
        Self {
            mode,
            default: None,
            ignored: Vec::new(),
            delimiter: None,
            required: false,
            relation_scoped: false,
            alias: None,
            nullable: false,
        }
    }
}

/// A group of allowed filters that the client addresses with one parameter.
///
/// The members are filters that are allowed on their own: the group only decides how they are
/// combined when the client sends the group name. The members keep the mode they were registered
/// with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilterGroup {
    conjunction: FilterConjunction,
    members: Vec<String>,
}

impl FilterGroup {
    /// A group whose members are combined with OR: `(a OR b)`.
    pub fn or<I, S>(members: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self::with_conjunction(FilterConjunction::Or, members)
    }

    /// A group whose members are combined with AND: `(a AND b)`.
    pub fn and<I, S>(members: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self::with_conjunction(FilterConjunction::And, members)
    }

    fn with_conjunction<I, S>(conjunction: FilterConjunction, members: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            conjunction,
            members: members.into_iter().map(Into::into).collect(),
        }
    }

    /// How the members are combined.
    pub fn conjunction(&self) -> FilterConjunction {
        self.conjunction
    }

    /// The names of the members.
    pub fn members(&self) -> &[String] {
        &self.members
    }
}

/// The filters and the filter groups that a request resolves to.
type ResolvedFilters<Ctx> = (Vec<AppliedFilter<Ctx>>, Vec<AppliedFilterGroup<Ctx>>);

/// One resolved filter: the relation it is scoped to, its values and the mode it is applied
/// with.
type ResolvedFilter<Ctx> = (Option<Vec<String>>, Vec<String>, FilterMode<Ctx>);

/// A group registered in the allowlist.
struct AllowedFilterGroup {
    conjunction: FilterConjunction,
    members: Vec<String>,
}

/// Validates [`RawQueryParams`] against allowlists and produces a [`ResolvedQueryPlan`].
pub struct QueryBuilder<Ctx> {
    allowed_filters: BTreeMap<String, AllowedFilter<Ctx>>,
    allowed_groups: BTreeMap<String, AllowedFilterGroup>,
    allowed_sorts: BTreeMap<String, AllowedSort<Ctx>>,
    allowed_includes: BTreeMap<Vec<String>, BTreeSet<IncludeKind>>,
    allowed_fields: BTreeMap<Option<String>, BTreeSet<String>>,
    default_sorts: Vec<String>,
    pagination_enabled: bool,
    default_page_size: Option<usize>,
    max_page_size: Option<usize>,
    /// The delimiter that splits the values of the filters; `None` disables the splitting.
    value_delimiter: Option<char>,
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
            allowed_groups: BTreeMap::new(),
            allowed_sorts: BTreeMap::new(),
            allowed_includes: BTreeMap::new(),
            allowed_fields: BTreeMap::new(),
            default_sorts: Vec::new(),
            pagination_enabled: false,
            default_page_size: None,
            max_page_size: None,
            value_delimiter: Some(','),
        }
    }

    /// Allows an exact-match filter.
    pub fn allow_filter(mut self, name: impl Into<String>) -> Self {
        self.set_mode(name.into(), FilterMode::Exact);
        self
    }

    /// Allows a partial-match filter. The integration builds the matching pattern.
    pub fn allow_partial_filter(mut self, name: impl Into<String>) -> Self {
        self.set_mode(name.into(), FilterMode::Partial);
        self
    }

    /// Allows a filter whose values must match the beginning of the column.
    pub fn allow_begins_with_filter(mut self, name: impl Into<String>) -> Self {
        self.set_mode(name.into(), FilterMode::BeginsWith);
        self
    }

    /// Allows a filter whose values must match the end of the column.
    pub fn allow_ends_with_filter(mut self, name: impl Into<String>) -> Self {
        self.set_mode(name.into(), FilterMode::EndsWith);
        self
    }

    /// Allows a filter compared with an explicit comparison operator.
    ///
    /// The operator comes from the application, never from the request: the client only sends the
    /// values. This mirrors the operator of spatie/laravel-query-builder, without the dynamic
    /// variant that would let the client choose a fragment of the query.
    pub fn allow_filter_with_operator(
        mut self,
        name: impl Into<String>,
        operator: FilterOperator,
    ) -> Self {
        self.set_mode(name.into(), FilterMode::Operator { operator });
        self
    }

    /// Allows a filter handled by custom code.
    pub fn allow_custom_filter(
        mut self,
        name: impl Into<String>,
        handler: impl FilterHandler<Ctx> + 'static,
    ) -> Self {
        self.set_mode(name.into(), FilterMode::Custom(Arc::new(handler)));
        self
    }

    /// Allows a filter whose condition the application builds.
    ///
    /// It is the counterpart of spatie/laravel-query-builder's `AllowedFilter::scope`: the
    /// handler receives the values the client sent and the matching of the filter, and decides
    /// what they mean. The name never becomes an identifier.
    ///
    /// Registering a matching mode after the scope keeps the handler: the matching only says how
    /// the values are matched. Registering a custom filter replaces the scope.
    pub fn allow_scope_filter(
        mut self,
        name: impl Into<String>,
        handler: impl ScopeHandler<Ctx> + 'static,
    ) -> Self {
        let name = name.into();
        let entry = self
            .allowed_filters
            .entry(name)
            .or_insert_with(|| AllowedFilter::with_mode(FilterMode::Exact));
        let match_mode = entry.mode.match_mode().unwrap_or(FilterMatchMode::Exact);
        entry.mode = FilterMode::Scope {
            handler: Arc::new(handler),
            match_mode,
        };
        self
    }

    /// Allows a filter that selects the deleted rows, the rows that are not deleted, or both.
    ///
    /// It is the counterpart of spatie/laravel-query-builder's `AllowedFilter::trashed`: the value
    /// the client sent decides the mode (`with`, `only` or `without`), and the application applies
    /// it to its soft deletes through the column map.
    ///
    /// The value is validated during the resolution: an unknown value is an
    /// `InvalidFilterValue`, not a silent fallback to the default.
    pub fn allow_trashed_filter(mut self, name: impl Into<String>) -> Self {
        self.set_mode(name.into(), FilterMode::Trashed(TrashedMode::Without));
        self
    }

    /// Sets the mode of a filter, keeping its default, ignored values and delimiter.
    fn set_mode(&mut self, name: String, mode: FilterMode<Ctx>) {
        let entry = self
            .allowed_filters
            .entry(name)
            .or_insert_with(|| AllowedFilter::with_mode(FilterMode::Exact));
        // A scope keeps its handler when the matching changes: the matching only says how the
        // values are matched, and the scope builds the condition.
        let scope = match &entry.mode {
            FilterMode::Scope { handler, .. } => Some(Arc::clone(handler)),
            _ => None,
        };
        if let (Some(handler), Some(match_mode)) = (scope, mode.match_mode()) {
            entry.mode = FilterMode::Scope {
                handler,
                match_mode,
            };
            return;
        }
        entry.mode = mode;
    }

    /// Applies a value when the filter is absent from the request.
    ///
    /// A value sent by the client wins over the default. This mirrors the default of
    /// spatie/laravel-query-builder.
    pub fn allow_filter_with_default(
        mut self,
        name: impl Into<String>,
        value: impl Into<String>,
    ) -> Self {
        let name = name.into();
        let entry = self
            .allowed_filters
            .entry(name)
            .or_insert_with(|| AllowedFilter::with_mode(FilterMode::Exact));
        entry.default = Some(value.into());
        self
    }

    /// Drops the given values from the filter.
    ///
    /// The comparison is strict: only the exact values registered here are ignored. When every
    /// value of the filter is ignored, the filter is not applied at all. This mirrors the ignore
    /// of spatie/laravel-query-builder.
    pub fn allow_filter_ignoring<I, S>(mut self, name: impl Into<String>, values: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let name = name.into();
        let ignored: Vec<String> = values
            .into_iter()
            .map(|value| value.as_ref().to_owned())
            .collect();
        let entry = self
            .allowed_filters
            .entry(name)
            .or_insert_with(|| AllowedFilter::with_mode(FilterMode::Exact));
        entry.ignored.extend(ignored);
        self
    }

    /// Sets the delimiter that splits the values of the filters.
    ///
    /// The default delimiter is `,`. A delimiter of `None` disables the splitting: the value the
    /// client sent is used as it is. One filter can override the global delimiter with
    /// [`Self::allow_filter_with_delimiter`].
    ///
    /// The delimiter only applies to the filter values; the sorts, the includes and the fields are
    /// always separated by commas.
    pub fn value_delimiter(mut self, delimiter: Option<char>) -> Self {
        self.value_delimiter = delimiter;
        self
    }

    /// Sets the delimiter that splits the values of one filter.
    ///
    /// The delimiter overrides the global one for this filter only. Registering the filter with a
    /// delimiter is enough to allow it: the filter behaves like an exact filter until another mode
    /// is registered.
    pub fn allow_filter_with_delimiter(mut self, name: impl Into<String>, delimiter: char) -> Self {
        let name = name.into();
        let entry = self
            .allowed_filters
            .entry(name)
            .or_insert_with(|| AllowedFilter::with_mode(FilterMode::Exact));
        entry.delimiter = Some(delimiter);
        self
    }

    /// Allows a filter that the request must contain.
    ///
    /// The resolution fails with [`QueryBuilderError::MissingRequiredFilter`] when the parameter
    /// is absent from the request. A default value does not replace the requirement: the client
    /// must send the parameter.
    ///
    /// This is an own extension, not parity with spatie/laravel-query-builder: Spatie 7.3.10 has
    /// no `required()` filter.
    pub fn allow_required_filter(mut self, name: impl Into<String>) -> Self {
        let name = name.into();
        let entry = self
            .allowed_filters
            .entry(name)
            .or_insert_with(|| AllowedFilter::with_mode(FilterMode::Exact));
        entry.required = true;
        self
    }

    /// Allows a group of filters that the client addresses with one parameter.
    ///
    /// The client sends the group as `filter[name]=value`; every member is compared with those
    /// values and the members are combined with the group's conjunction. The members must be
    /// allowed filters of their own: the group uses the mode each member was registered with.
    ///
    /// The default, the ignored values and the required flag of the members apply to the filters
    /// used on their own, not to the group.
    pub fn allow_filter_group(mut self, name: impl Into<String>, group: FilterGroup) -> Self {
        self.allowed_groups.insert(
            name.into(),
            AllowedFilterGroup {
                conjunction: group.conjunction,
                members: group.members,
            },
        );
        self
    }

    /// Allows a filter with an internal name.
    ///
    /// The client sends the public name and the integration maps the internal one: the public
    /// name stays the only thing the client can send, and the plan carries the internal name.
    ///
    /// It is the counterpart of the internal name of spatie/laravel-query-builder. Registering a
    /// matching mode afterwards keeps the alias.
    pub fn allow_filter_with_alias(
        mut self,
        public: impl Into<String>,
        internal: impl Into<String>,
    ) -> Self {
        let public = public.into();
        let entry = self
            .allowed_filters
            .entry(public)
            .or_insert_with(|| AllowedFilter::with_mode(FilterMode::Exact));
        entry.alias = Some(internal.into());
        self
    }

    /// Allows a filter that accepts an empty value.
    ///
    /// The empty value reaches the plan and the handler like any other value, so the application
    /// decides what it means (a null column, an empty string, nothing at all). A filter that does
    /// not opt in rejects an empty value with a `MalformedQuery`: an empty value is never
    /// interpreted as "no filter".
    ///
    /// It is the counterpart of spatie/laravel-query-builder's `AllowedFilter::nullable`, with the
    /// strict default of the crate.
    pub fn allow_nullable_filter(mut self, name: impl Into<String>) -> Self {
        let name = name.into();
        let entry = self
            .allowed_filters
            .entry(name)
            .or_insert_with(|| AllowedFilter::with_mode(FilterMode::Exact));
        entry.nullable = true;
        self
    }

    /// Allows a filter that is scoped to a relation.
    ///
    /// The filter keeps the root rows that have a related row matching the values: the name
    /// carries the relation path, so `posts.title` is the `title` column of the `posts`
    /// relation. The name must have a relation path; a filter without one is rejected when the
    /// request is resolved.
    ///
    /// A filter registered only with [`Self::allow_filter`] keeps the whole name, even when it
    /// has dots: the name is resolved through the column map of the application.
    ///
    /// The relation itself is mapped by the application: the SeaORM adapter applies the filter
    /// as a correlated `EXISTS` and the Laravel Rust adapter applies it with `has_where`.
    pub fn allow_relation_filter(mut self, name: impl Into<String>) -> Self {
        let name = name.into();
        let entry = self
            .allowed_filters
            .entry(name)
            .or_insert_with(|| AllowedFilter::with_mode(FilterMode::Exact));
        entry.relation_scoped = true;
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
    pub fn allow_include(self, path: impl Into<String>) -> Self {
        self.allow_include_kind(path, IncludeKind::Relation)
    }

    /// Allows a count include, requested as `include=postsCount`.
    ///
    /// The count is projected next to the root row, like `withCount` in Laravel. Only relations
    /// of the root resource can be counted.
    pub fn allow_count_include(self, path: impl Into<String>) -> Self {
        self.allow_include_kind(path, IncludeKind::Count)
    }

    /// Allows an exists include, requested as `include=postsExists`.
    ///
    /// The check is projected next to the root row, like `withExists` in Laravel. Only relations
    /// of the root resource can be checked.
    pub fn allow_exists_include(self, path: impl Into<String>) -> Self {
        self.allow_include_kind(path, IncludeKind::Exists)
    }

    /// Allows a sum include, requested as `include=postsSum`.
    ///
    /// The sum is projected next to the root row, like `withSum` in Laravel. Only relations of the
    /// root resource can be aggregated.
    pub fn allow_sum_include(self, path: impl Into<String>) -> Self {
        self.allow_include_kind(path, IncludeKind::Aggregate(Aggregate::Sum))
    }

    /// Allows a max include, requested as `include=postsMax`.
    pub fn allow_max_include(self, path: impl Into<String>) -> Self {
        self.allow_include_kind(path, IncludeKind::Aggregate(Aggregate::Max))
    }

    /// Allows a min include, requested as `include=postsMin`.
    pub fn allow_min_include(self, path: impl Into<String>) -> Self {
        self.allow_include_kind(path, IncludeKind::Aggregate(Aggregate::Min))
    }

    /// Allows an average include, requested as `include=postsAvg`.
    pub fn allow_avg_include(self, path: impl Into<String>) -> Self {
        self.allow_include_kind(path, IncludeKind::Aggregate(Aggregate::Avg))
    }

    /// Allows an include that the application resolves itself.
    ///
    /// The include is requested by its name (`include=postsTotal`) and the application decides
    /// what it does with the query: it is the counterpart of the custom include of
    /// spatie/laravel-query-builder.
    pub fn allow_custom_include(self, path: impl Into<String>) -> Self {
        self.allow_include_kind(path, IncludeKind::Custom)
    }

    fn allow_include_kind(mut self, path: impl Into<String>, kind: IncludeKind) -> Self {
        let path = path.into();
        if let Ok(segments) = split_include_path(&path) {
            self.allowed_includes
                .entry(segments)
                .or_default()
                .insert(kind);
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
        let (filters, groups) = self.resolve_filters(params)?;
        let sorts = self.resolve_sorts(params)?;
        let includes = self.resolve_includes(params)?;
        let fields = self.resolve_fields(params)?;
        let pagination = self.resolve_pagination(params)?;
        Ok(ResolvedQueryPlan {
            filters,
            groups,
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
            match &filter.mode {
                FilterMode::Custom(handler) => {
                    handler.apply(ctx, &filter.field, &filter.values)?;
                }
                FilterMode::Scope {
                    handler,
                    match_mode,
                } => {
                    handler.apply(ctx, &filter.field, &filter.values, *match_mode)?;
                }
                _ => {}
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
    ) -> Result<ResolvedFilters<Ctx>, QueryBuilderError> {
        let mut resolved: BTreeMap<String, ResolvedFilter<Ctx>> = BTreeMap::new();
        let mut groups: Vec<AppliedFilterGroup<Ctx>> = Vec::new();

        for (name, values) in &params.filters {
            if let Some(group) = self.allowed_groups.get(name) {
                if self.allowed_filters.contains_key(name) {
                    return Err(QueryBuilderError::MalformedQuery(format!(
                        "`{name}` is registered as a filter and as a filter group"
                    )));
                }
                groups.push(self.resolve_group(name, group, values)?);
                continue;
            }
            let allowed = self
                .allowed_filters
                .get(name)
                .ok_or_else(|| QueryBuilderError::DisallowedFilter(name.clone()))?;
            // The per-filter delimiter wins over the global one (#36).
            let delimiter = allowed.delimiter.or(self.value_delimiter);
            let mut effective: Vec<String> = Vec::new();
            for raw in values {
                if raw.is_empty() {
                    // An empty value is only accepted by a nullable filter (#45).
                    if !allowed.nullable {
                        return Err(QueryBuilderError::MalformedQuery(format!(
                            "`{name}` must not be empty"
                        )));
                    }
                    effective.push(String::new());
                    continue;
                }
                effective.extend(split_values(raw, delimiter, name)?);
            }
            effective.retain(|value| !allowed.ignored.iter().any(|ignored| ignored == value));
            if effective.is_empty() {
                if allowed.required {
                    return Err(QueryBuilderError::MissingRequiredFilter(name.clone()));
                }
                continue;
            }
            match &allowed.mode {
                FilterMode::Custom(handler) => handler.validate(name, &effective)?,
                FilterMode::Scope { handler, .. } => handler.validate(name, &effective)?,
                _ => {}
            }
            let relation = self.filter_scope(name, allowed)?;
            let mode = self.filter_mode(name, allowed, &effective)?;
            resolved.insert(name.clone(), (relation, effective, mode));
        }

        for (name, allowed) in &self.allowed_filters {
            if allowed.required && !params.filters.contains_key(name) {
                return Err(QueryBuilderError::MissingRequiredFilter(name.clone()));
            }
        }

        for (name, allowed) in &self.allowed_filters {
            if params.filters.contains_key(name) {
                continue;
            }
            let Some(default) = &allowed.default else {
                continue;
            };
            match &allowed.mode {
                FilterMode::Custom(handler) => {
                    handler.validate(name, std::slice::from_ref(default))?
                }
                FilterMode::Scope { handler, .. } => {
                    handler.validate(name, std::slice::from_ref(default))?;
                }
                _ => {}
            }
            let relation = self.filter_scope(name, allowed)?;
            let mode = self.filter_mode(name, allowed, std::slice::from_ref(default))?;
            resolved.insert(name.clone(), (relation, vec![default.clone()], mode));
        }

        let mut out = Vec::with_capacity(resolved.len());
        for (field, (relation, values, mode)) in resolved {
            // The plan carries the internal name: the integration maps it without knowing the
            // public one (#44).
            let field = self
                .allowed_filters
                .get(&field)
                .and_then(|allowed| allowed.alias.clone())
                .unwrap_or(field);
            out.push(AppliedFilter {
                field,
                relation,
                mode,
                values,
            });
        }
        Ok((out, groups))
    }

    /// The mode the filter is applied with.
    ///
    /// The mode of a soft-delete filter comes from the value the client sent, so it is resolved
    /// here instead of being taken from the allowlist.
    fn filter_mode(
        &self,
        name: &str,
        allowed: &AllowedFilter<Ctx>,
        values: &[String],
    ) -> Result<FilterMode<Ctx>, QueryBuilderError> {
        match &allowed.mode {
            FilterMode::Trashed(_) => Ok(FilterMode::Trashed(resolve_trashed_mode(name, values)?)),
            other => Ok(other.clone()),
        }
    }

    /// The relation a filter is scoped to, when it was registered as a relation filter.
    ///
    /// A filter that is not relation-scoped keeps its whole name, even when it has dots.
    fn filter_scope(
        &self,
        name: &str,
        allowed: &AllowedFilter<Ctx>,
    ) -> Result<Option<Vec<String>>, QueryBuilderError> {
        if !allowed.relation_scoped {
            return Ok(None);
        }
        let Some(relation) = filter_relation(name) else {
            return Err(QueryBuilderError::MalformedQuery(format!(
                "the relation filter `{name}` must carry a relation path"
            )));
        };
        match &allowed.mode {
            FilterMode::Custom(_) => {
                return Err(QueryBuilderError::MalformedQuery(format!(
                    "filter `{name}` uses a custom handler and cannot be scoped to a relation"
                )));
            }
            FilterMode::Scope { .. } => {
                return Err(QueryBuilderError::MalformedQuery(format!(
                    "filter `{name}` uses a scope handler and cannot be scoped to a relation"
                )));
            }
            FilterMode::Trashed(_) => {
                return Err(QueryBuilderError::MalformedQuery(format!(
                    "filter `{name}` is a soft-delete filter and cannot be scoped to a relation"
                )));
            }
            _ => {}
        }
        Ok(Some(relation))
    }

    /// Resolves a filter group the client sent as `filter[name]=value`.
    ///
    /// The members must be allowed filters of their own: a member that is not allowed is a
    /// `DisallowedFilter`. A member with a custom handler cannot take part in a group, because a
    /// custom handler mutates the query instead of building a condition.
    fn resolve_group(
        &self,
        name: &str,
        group: &AllowedFilterGroup,
        raw_values: &[String],
    ) -> Result<AppliedFilterGroup<Ctx>, QueryBuilderError> {
        let mut values: Vec<String> = Vec::new();
        for raw in raw_values {
            values.extend(split_values(raw, self.value_delimiter, name)?);
        }

        let mut members = Vec::with_capacity(group.members.len());
        for member in &group.members {
            let allowed = self
                .allowed_filters
                .get(member)
                .ok_or_else(|| QueryBuilderError::DisallowedFilter(member.clone()))?;
            if allowed.relation_scoped {
                return Err(QueryBuilderError::MalformedQuery(format!(
                    "filter group `{name}` cannot use the relation filter `{member}`"
                )));
            }
            match &allowed.mode {
                FilterMode::Custom(_) => {
                    return Err(QueryBuilderError::MalformedQuery(format!(
                        "filter group `{name}` cannot use the custom filter `{member}`"
                    )));
                }
                FilterMode::Scope { .. } => {
                    return Err(QueryBuilderError::MalformedQuery(format!(
                        "filter group `{name}` cannot use the scope filter `{member}`"
                    )));
                }
                FilterMode::Trashed(_) => {
                    return Err(QueryBuilderError::MalformedQuery(format!(
                        "filter group `{name}` cannot use the soft-delete filter `{member}`"
                    )));
                }
                _ => {}
            }
            members.push(FilterGroupMember {
                // The group carries the internal name of the member (#44).
                field: allowed.alias.clone().unwrap_or_else(|| member.clone()),
                mode: allowed.mode.clone(),
            });
        }

        Ok(AppliedFilterGroup {
            name: name.to_owned(),
            conjunction: group.conjunction,
            values,
            members,
        })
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
            let resolved = self
                .resolve_include(&segments)
                .ok_or_else(|| QueryBuilderError::DisallowedInclude(raw.clone()))?;
            if seen.insert(resolved.clone()) {
                out.push(resolved);
            }
        }
        Ok(out)
    }

    /// Resolves one requested include to an allowed path and kind.
    ///
    /// A requested path matches when it is allowed as a relation, or when it ends with the
    /// `Count` or `Exists` suffix of an allowed root relation.
    fn resolve_include(&self, segments: &[String]) -> Option<IncludePath> {
        if let Some(kinds) = self.allowed_includes.get(segments) {
            if kinds.contains(&IncludeKind::Relation) {
                return Some(IncludePath::new(segments.to_vec()));
            }
            if kinds.contains(&IncludeKind::Custom) {
                return Some(IncludePath::with_kind(
                    segments.to_vec(),
                    IncludeKind::Custom,
                ));
            }
        }

        let (last, rest) = segments.split_last()?;
        if !rest.is_empty() {
            return None;
        }
        for (suffix, kind) in [
            ("Count", IncludeKind::Count),
            ("Exists", IncludeKind::Exists),
            ("Sum", IncludeKind::Aggregate(Aggregate::Sum)),
            ("Max", IncludeKind::Aggregate(Aggregate::Max)),
            ("Min", IncludeKind::Aggregate(Aggregate::Min)),
            ("Avg", IncludeKind::Aggregate(Aggregate::Avg)),
        ] {
            let Some(base) = last.strip_suffix(suffix) else {
                continue;
            };
            if base.is_empty() {
                continue;
            }
            let base_path = vec![base.to_owned()];
            if let Some(kinds) = self.allowed_includes.get(&base_path)
                && kinds.contains(&kind)
            {
                return Some(IncludePath::with_kind(base_path, kind));
            }
        }
        None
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
            Self::BeginsWith => Self::BeginsWith,
            Self::EndsWith => Self::EndsWith,
            Self::Operator { operator } => Self::Operator {
                operator: *operator,
            },
            Self::Custom(handler) => Self::Custom(Arc::clone(handler)),
            Self::Scope {
                handler,
                match_mode,
            } => Self::Scope {
                handler: Arc::clone(handler),
                match_mode: *match_mode,
            },
            Self::Trashed(mode) => Self::Trashed(*mode),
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

/// The relation a filter name is scoped to.
///
/// `status` is a column of the root resource; `posts.title` is the `title` column of the
/// `posts` relation, and `posts.comments.title` the `title` column of the `comments` relation of
/// `posts`. A name with an empty segment is not a relation scope.
fn filter_relation(name: &str) -> Option<Vec<String>> {
    let (relation, column) = name.rsplit_once('.')?;
    if relation.is_empty() || column.is_empty() {
        return None;
    }
    let segments: Vec<String> = relation.split('.').map(str::to_owned).collect();
    if segments.iter().any(String::is_empty) {
        return None;
    }
    Some(segments)
}

/// Resolves the mode of a soft-delete filter from the values the client sent.
///
/// The values are `with`, `only` and `without`: they decide whether the deleted rows are kept,
/// are the only ones, or are excluded. Any other value is rejected instead of falling back to a
/// default.
fn resolve_trashed_mode(name: &str, values: &[String]) -> Result<TrashedMode, QueryBuilderError> {
    let [value] = values else {
        return Err(QueryBuilderError::InvalidFilterValue {
            filter: name.to_owned(),
            value: values.join(","),
            reason: "a soft-delete filter takes a single value: with, only or without".to_owned(),
        });
    };
    match value.as_str() {
        "with" => Ok(TrashedMode::With),
        "only" => Ok(TrashedMode::Only),
        "without" => Ok(TrashedMode::Without),
        _ => Err(QueryBuilderError::InvalidFilterValue {
            filter: name.to_owned(),
            value: value.clone(),
            reason: "expected `with`, `only` or `without`".to_owned(),
        }),
    }
}

/// Splits the raw value of a filter with its delimiter.
///
/// A delimiter of `None` keeps the value as it is. The tokens are trimmed and the empty ones are
/// discarded; a value that leaves nothing behind is malformed.
fn split_values(
    raw: &str,
    delimiter: Option<char>,
    name: &str,
) -> Result<Vec<String>, QueryBuilderError> {
    let Some(delimiter) = delimiter else {
        return Ok(vec![raw.to_owned()]);
    };
    let tokens: Vec<String> = raw
        .split(delimiter)
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .map(str::to_owned)
        .collect();
    if tokens.is_empty() {
        return Err(QueryBuilderError::MalformedQuery(format!(
            "`{name}` must not be empty"
        )));
    }
    Ok(tokens)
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
    use crate::plan::{
        Aggregate, FilterConjunction, FilterMatchMode, FilterMode, FilterOperator, IncludeKind,
        RelationFilterMode, ResolvedPagination, ResolvedQueryPlan, SortDirection, TrashedMode,
    };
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

    // #25
    #[test]
    fn allows_every_comparison_operator() {
        for operator in [
            FilterOperator::Equal,
            FilterOperator::NotEqual,
            FilterOperator::LessThan,
            FilterOperator::LessThanOrEqual,
            FilterOperator::GreaterThan,
            FilterOperator::GreaterThanOrEqual,
        ] {
            let plan = QueryBuilder::<FakeQuery>::new()
                .allow_filter_with_operator("salary", operator)
                .resolve(&params("filter[salary]=300"))
                .unwrap();
            assert_eq!(plan.filters.len(), 1);
            assert_eq!(plan.filters[0].field, "salary");
            assert_eq!(plan.filters[0].operator(), Some(operator));
        }
    }

    #[test]
    fn rejects_a_disallowed_filter_registered_with_an_operator() {
        let err = QueryBuilder::<FakeQuery>::new()
            .allow_filter_with_operator("salary", FilterOperator::GreaterThan)
            .resolve(&params("filter[role]=admin"))
            .err()
            .unwrap();
        assert_eq!(err, QueryBuilderError::DisallowedFilter("role".into()));
    }

    #[test]
    fn a_filter_registered_with_an_operator_keeps_its_values() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_filter_with_operator("salary", FilterOperator::LessThan)
            .resolve(&params("filter[salary]=100,200"))
            .unwrap();
        assert_eq!(plan.filters[0].values, ["100", "200"]);
    }

    // #27
    #[test]
    fn distinguishes_the_three_partial_matching_modes() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_partial_filter("anywhere")
            .allow_begins_with_filter("prefix")
            .allow_ends_with_filter("suffix")
            .resolve(&params(
                "filter[anywhere]=a&filter[prefix]=b&filter[suffix]=c",
            ))
            .unwrap();
        assert!(matches!(plan.filters[0].mode, FilterMode::Partial));
        assert!(matches!(plan.filters[1].mode, FilterMode::BeginsWith));
        assert!(matches!(plan.filters[2].mode, FilterMode::EndsWith));
    }

    // #26
    #[test]
    fn resolves_count_and_exists_includes() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_count_include("posts")
            .allow_exists_include("posts")
            .resolve(&params("include=postsCount,postsExists"))
            .unwrap();
        assert_eq!(plan.includes.len(), 2);
        assert_eq!(plan.includes[0].segments(), ["posts"]);
        assert_eq!(plan.includes[0].kind(), IncludeKind::Count);
        assert_eq!(plan.includes[1].segments(), ["posts"]);
        assert_eq!(plan.includes[1].kind(), IncludeKind::Exists);
    }

    #[test]
    fn rejects_a_count_include_that_is_not_allowed() {
        let err = QueryBuilder::<FakeQuery>::new()
            .allow_include("posts")
            .resolve(&params("include=postsCount"))
            .err()
            .unwrap();
        assert_eq!(
            err,
            QueryBuilderError::DisallowedInclude("postsCount".into())
        );
    }

    #[test]
    fn a_relation_include_stays_a_relation() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_include("posts")
            .allow_count_include("posts")
            .resolve(&params("include=posts"))
            .unwrap();
        assert_eq!(plan.includes[0].kind(), IncludeKind::Relation);
    }

    // #28
    #[test]
    fn applies_the_default_value_when_the_filter_is_absent() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_filter_with_default("status", "active")
            .resolve(&params(""))
            .unwrap();
        assert_eq!(plan.filters.len(), 1);
        assert_eq!(plan.filters[0].field, "status");
        assert_eq!(plan.filters[0].values, ["active"]);
    }

    #[test]
    fn the_requested_value_wins_over_the_default_value() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_filter_with_default("status", "active")
            .resolve(&params("filter[status]=pending"))
            .unwrap();
        assert_eq!(plan.filters.len(), 1);
        assert_eq!(plan.filters[0].values, ["pending"]);
    }

    #[test]
    fn discards_only_the_ignored_values() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_filter_ignoring("status", ["all"])
            .resolve(&params("filter[status]=active,all"))
            .unwrap();
        assert_eq!(plan.filters.len(), 1);
        assert_eq!(plan.filters[0].values, ["active"]);
    }

    #[test]
    fn skips_the_filter_when_every_value_is_ignored() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_filter_ignoring("status", ["all", "none"])
            .resolve(&params("filter[status]=all,none"))
            .unwrap();
        assert!(plan.filters.is_empty());
    }

    #[test]
    fn ignores_values_strictly() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_filter_ignoring("status", ["all"])
            .resolve(&params("filter[status]=ALL,all"))
            .unwrap();
        assert_eq!(plan.filters[0].values, ["ALL"]);
    }

    #[test]
    fn a_default_filter_is_not_applied_twice() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_filter_with_default("status", "active")
            .allow_filter_with_default("kind", "post")
            .resolve(&params("filter[kind]=page"))
            .unwrap();
        assert_eq!(plan.filters.len(), 2);
        assert_eq!(plan.filters[0].field, "kind");
        assert_eq!(plan.filters[0].values, ["page"]);
        assert_eq!(plan.filters[1].field, "status");
        assert_eq!(plan.filters[1].values, ["active"]);
    }

    #[test]
    fn default_builder_is_an_empty_allowlist() {
        let builder = QueryBuilder::<FakeQuery>::default();
        let err = builder.resolve_str("filter[age]=21").err().unwrap();
        assert_eq!(err, QueryBuilderError::DisallowedFilter("age".into()));
    }

    // #35 review: the relation scope is opt-in.
    #[test]
    fn a_dotted_filter_name_is_not_a_relation_scope_by_default() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_filter("author.name")
            .resolve(&params("filter[author.name]=x"))
            .unwrap();

        assert!(plan.filters[0].relation.is_none());
        assert_eq!(plan.filters[0].column(), "author.name");
    }

    #[test]
    fn a_dotted_filter_name_is_scoped_to_a_relation() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_relation_filter("posts.title")
            .resolve(&params("filter[posts.title]=x"))
            .unwrap();

        let relation = plan.filters[0].relation.as_ref().unwrap();
        assert_eq!(relation.len(), 1);
        assert_eq!(relation[0], "posts");
        assert_eq!(plan.filters[0].column(), "title");
    }

    #[test]
    fn a_relation_filter_without_a_relation_path_is_rejected() {
        let err = QueryBuilder::<FakeQuery>::new()
            .allow_relation_filter("title")
            .resolve(&params("filter[title]=x"))
            .err()
            .unwrap();
        assert!(matches!(err, QueryBuilderError::MalformedQuery(_)));
    }

    #[test]
    fn a_relation_filter_with_an_empty_path_segment_is_rejected() {
        let err = QueryBuilder::<FakeQuery>::new()
            .allow_relation_filter("posts..title")
            .resolve(&params("filter[posts..title]=x"))
            .err()
            .unwrap();
        assert!(matches!(err, QueryBuilderError::MalformedQuery(_)));
    }

    #[test]
    fn a_root_filter_has_no_relation() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_filter("status")
            .resolve(&params("filter[status]=x"))
            .unwrap();

        assert!(plan.filters[0].relation.is_none());
        assert_eq!(plan.filters[0].column(), "status");
    }

    #[test]
    fn an_unregistered_relation_filter_is_rejected() {
        let err = QueryBuilder::<FakeQuery>::new()
            .allow_filter("status")
            .resolve(&params("filter[posts.title]=x"))
            .err()
            .unwrap();
        assert_eq!(
            err,
            QueryBuilderError::DisallowedFilter("posts.title".into())
        );
    }

    #[test]
    fn a_nested_relation_path_is_kept() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_relation_filter("posts.comments.title")
            .resolve(&params("filter[posts.comments.title]=x"))
            .unwrap();

        let relation = plan.filters[0].relation.as_ref().unwrap();
        assert_eq!(relation.len(), 2);
        assert_eq!(relation[0], "posts");
        assert_eq!(relation[1], "comments");
        assert_eq!(plan.filters[0].column(), "title");
    }

    #[test]
    fn a_custom_handler_cannot_be_scoped_to_a_relation() {
        struct Custom;
        impl FilterHandler<FakeQuery> for Custom {
            fn apply(
                &self,
                _ctx: &mut FakeQuery,
                _field: &str,
                _values: &[String],
            ) -> Result<(), QueryBuilderError> {
                Ok(())
            }
        }

        let err = QueryBuilder::<FakeQuery>::new()
            .allow_custom_filter("posts.title", Custom)
            .allow_relation_filter("posts.title")
            .resolve(&params("filter[posts.title]=x"))
            .err()
            .unwrap();
        assert!(matches!(err, QueryBuilderError::MalformedQuery(_)));
    }

    #[test]
    fn a_relation_filter_cannot_be_a_group_member() {
        let err = QueryBuilder::<FakeQuery>::new()
            .allow_relation_filter("posts.title")
            .allow_filter_group("q", FilterGroup::or(["posts.title"]))
            .resolve(&params("filter[q]=x"))
            .err()
            .unwrap();
        assert!(matches!(err, QueryBuilderError::MalformedQuery(_)));
    }

    #[test]
    fn a_relation_filter_keeps_its_mode() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_relation_filter("posts.title")
            .allow_partial_filter("posts.title")
            .resolve(&params("filter[posts.title]=x"))
            .unwrap();

        assert!(matches!(plan.filters[0].mode, FilterMode::Partial));
        assert_eq!(
            plan.filters[0].relation_mode().unwrap(),
            RelationFilterMode::Partial
        );
    }

    // #38
    #[test]
    fn resolves_a_filter_group_with_its_members() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_partial_filter("first_name")
            .allow_partial_filter("last_name")
            .allow_filter_group("q", FilterGroup::or(["first_name", "last_name"]))
            .resolve(&params("filter[q]=John"))
            .unwrap();

        assert_eq!(plan.groups.len(), 1);
        assert_eq!(plan.groups[0].name, "q");
        assert_eq!(plan.groups[0].conjunction, FilterConjunction::Or);
        assert_eq!(plan.groups[0].values, ["John"]);
        assert_eq!(plan.groups[0].members.len(), 2);
        assert_eq!(plan.groups[0].members[0].field, "first_name");
        assert_eq!(plan.groups[0].members[1].field, "last_name");
        assert!(matches!(
            plan.groups[0].members[0].mode,
            FilterMode::Partial
        ));
    }

    #[test]
    fn a_group_does_not_produce_a_plain_filter() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_partial_filter("first_name")
            .allow_filter_group("q", FilterGroup::or(["first_name"]))
            .resolve(&params("filter[q]=John"))
            .unwrap();

        assert!(plan.filters.is_empty());
    }

    #[test]
    fn a_group_member_that_is_not_allowed_is_rejected() {
        let err = QueryBuilder::<FakeQuery>::new()
            .allow_filter_group("q", FilterGroup::or(["first_name"]))
            .resolve(&params("filter[q]=John"))
            .err()
            .unwrap();
        assert_eq!(
            err,
            QueryBuilderError::DisallowedFilter("first_name".into())
        );
    }

    // #35 review
    #[test]
    fn a_name_that_is_a_filter_and_a_group_is_rejected() {
        let err = QueryBuilder::<FakeQuery>::new()
            .allow_filter("q")
            .allow_filter("status")
            .allow_filter_group("q", FilterGroup::or(["status"]))
            .resolve(&params("filter[q]=x"))
            .err()
            .unwrap();
        assert!(matches!(err, QueryBuilderError::MalformedQuery(_)));
    }

    #[test]
    fn a_group_that_is_not_allowed_is_rejected() {
        let err = QueryBuilder::<FakeQuery>::new()
            .allow_filter("status")
            .resolve(&params("filter[q]=John"))
            .err()
            .unwrap();
        assert_eq!(err, QueryBuilderError::DisallowedFilter("q".into()));
    }

    #[test]
    fn the_members_of_a_group_can_also_be_used_on_their_own() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_partial_filter("first_name")
            .allow_filter_group("q", FilterGroup::or(["first_name"]))
            .resolve(&params("filter[first_name]=John"))
            .unwrap();

        assert_eq!(plan.filters.len(), 1);
        assert_eq!(plan.filters[0].field, "first_name");
        assert!(plan.groups.is_empty());
    }

    #[test]
    fn an_and_group_keeps_its_conjunction() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_filter("status")
            .allow_filter("kind")
            .allow_filter_group("q", FilterGroup::and(["status", "kind"]))
            .resolve(&params("filter[q]=John"))
            .unwrap();

        assert_eq!(plan.groups[0].conjunction, FilterConjunction::And);
    }

    #[test]
    fn a_group_with_a_custom_member_is_rejected() {
        struct Custom;
        impl FilterHandler<FakeQuery> for Custom {
            fn apply(
                &self,
                _ctx: &mut FakeQuery,
                _field: &str,
                _values: &[String],
            ) -> Result<(), QueryBuilderError> {
                Ok(())
            }
        }

        let err = QueryBuilder::<FakeQuery>::new()
            .allow_custom_filter("name", Custom)
            .allow_filter_group("q", FilterGroup::or(["name"]))
            .resolve(&params("filter[q]=John"))
            .err()
            .unwrap();
        assert!(matches!(err, QueryBuilderError::MalformedQuery(_)));
    }

    #[test]
    fn the_values_of_a_group_are_split_with_the_global_delimiter() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_filter("status")
            .allow_filter_group("q", FilterGroup::or(["status"]))
            .value_delimiter(Some('|'))
            .resolve(&params("filter[q]=a|b"))
            .unwrap();

        assert_eq!(plan.groups[0].values, ["a", "b"]);
    }

    // #40
    #[test]
    fn a_required_filter_that_is_absent_is_rejected() {
        let err = QueryBuilder::<FakeQuery>::new()
            .allow_required_filter("tenant")
            .resolve(&params(""))
            .err()
            .unwrap();
        assert_eq!(
            err,
            QueryBuilderError::MissingRequiredFilter("tenant".into())
        );
    }

    #[test]
    fn a_required_filter_that_is_present_behaves_like_any_other_filter() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_required_filter("tenant")
            .resolve(&params("filter[tenant]=acme"))
            .unwrap();
        assert_eq!(plan.filters.len(), 1);
        assert_eq!(plan.filters[0].field, "tenant");
        assert_eq!(plan.filters[0].values, ["acme"]);
    }

    #[test]
    fn a_required_filter_keeps_its_mode_when_it_is_registered_later() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_required_filter("name")
            .allow_partial_filter("name")
            .resolve(&params("filter[name]=acme"))
            .unwrap();
        assert!(matches!(plan.filters[0].mode, FilterMode::Partial));
    }

    #[test]
    fn a_required_filter_whose_values_are_all_ignored_is_rejected() {
        let err = QueryBuilder::<FakeQuery>::new()
            .allow_required_filter("tenant")
            .allow_filter_ignoring("tenant", ["all"])
            .resolve(&params("filter[tenant]=all"))
            .err()
            .unwrap();
        assert_eq!(
            err,
            QueryBuilderError::MissingRequiredFilter("tenant".into())
        );
    }

    // #35 review
    #[test]
    fn a_required_filter_keeps_the_requirement_when_the_mode_is_registered_later() {
        let err = QueryBuilder::<FakeQuery>::new()
            .allow_partial_filter("name")
            .allow_required_filter("name")
            .resolve(&params(""))
            .err()
            .unwrap();
        assert_eq!(err, QueryBuilderError::MissingRequiredFilter("name".into()));
    }

    #[test]
    fn a_filter_that_is_not_required_is_never_rejected_for_being_absent() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_filter("status")
            .resolve(&params(""))
            .unwrap();
        assert!(plan.filters.is_empty());
    }

    // #36
    #[test]
    fn splits_the_filter_values_with_the_default_delimiter() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_filter("status")
            .resolve(&params("filter[status]=active,pending"))
            .unwrap();
        assert_eq!(plan.filters[0].values, ["active", "pending"]);
    }

    #[test]
    fn a_global_delimiter_replaces_the_comma() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_filter("voltage")
            .value_delimiter(Some('|'))
            .resolve(&params("filter[voltage]=12,4V|4,7V"))
            .unwrap();
        assert_eq!(plan.filters[0].values, ["12,4V", "4,7V"]);
    }

    #[test]
    fn a_per_filter_delimiter_overrides_the_global_one() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_filter("voltage")
            .allow_filter_with_delimiter("voltage", '|')
            .value_delimiter(Some(';'))
            .resolve(&params("filter[voltage]=12,4V|4,7V"))
            .unwrap();
        assert_eq!(plan.filters[0].values, ["12,4V", "4,7V"]);
    }

    #[test]
    fn the_splitting_can_be_disabled() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_filter("name")
            .value_delimiter(None)
            .resolve(&params("filter[name]=a,b"))
            .unwrap();
        assert_eq!(plan.filters[0].values, ["a,b"]);
    }

    #[test]
    fn a_per_filter_delimiter_applies_when_the_splitting_is_disabled_globally() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_filter("voltage")
            .allow_filter_with_delimiter("voltage", '|')
            .value_delimiter(None)
            .resolve(&params("filter[voltage]=12,4V|4,7V"))
            .unwrap();
        assert_eq!(plan.filters[0].values, ["12,4V", "4,7V"]);
    }

    #[test]
    fn a_value_that_splits_into_nothing_is_malformed() {
        let err = QueryBuilder::<FakeQuery>::new()
            .allow_filter("status")
            .resolve(&params("filter[status]=,"))
            .err()
            .unwrap();
        assert!(matches!(err, QueryBuilderError::MalformedQuery(_)));
    }

    #[test]
    fn the_ignored_values_still_apply_after_the_split() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_filter("status")
            .allow_filter_ignoring("status", ["all"])
            .resolve(&params("filter[status]=active,all"))
            .unwrap();
        assert_eq!(plan.filters[0].values, ["active"]);
    }

    #[test]
    fn a_delimiter_registers_the_filter_when_it_is_not_allowed_yet() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_filter_with_delimiter("voltage", '|')
            .resolve(&params("filter[voltage]=a|b"))
            .unwrap();
        assert_eq!(plan.filters[0].values, ["a", "b"]);
    }

    #[test]
    fn the_per_filter_delimiter_survives_a_later_mode_registration() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_filter_with_delimiter("name", '|')
            .allow_partial_filter("name")
            .resolve(&params("filter[name]=a|b"))
            .unwrap();
        assert_eq!(plan.filters[0].values, ["a", "b"]);
        assert!(matches!(plan.filters[0].mode, FilterMode::Partial));
    }

    // #42
    struct Scope;
    impl ScopeHandler<FakeQuery> for Scope {
        fn apply(
            &self,
            ctx: &mut FakeQuery,
            field: &str,
            values: &[String],
            mode: FilterMatchMode,
        ) -> Result<(), QueryBuilderError> {
            ctx.calls.push(format!(
                "{field}:{}:{}",
                values.join(","),
                match mode {
                    FilterMatchMode::Exact => "exact",
                    FilterMatchMode::Partial => "partial",
                    FilterMatchMode::BeginsWith => "begins",
                    FilterMatchMode::EndsWith => "ends",
                    FilterMatchMode::Operator(_) => "operator",
                }
            ));
            Ok(())
        }
    }

    #[test]
    fn a_scope_filter_receives_the_values_the_client_sent() {
        let builder = QueryBuilder::<FakeQuery>::new().allow_scope_filter("popular", Scope);
        let plan = builder.resolve(&params("filter[popular]=a,b")).unwrap();

        assert_eq!(plan.filters[0].field, "popular");
        assert_eq!(plan.filters[0].values, ["a", "b"]);

        let mut ctx = FakeQuery::default();
        builder.apply_custom_handlers(&mut ctx, &plan).unwrap();
        assert_eq!(ctx.calls, ["popular:a,b:exact"]);
    }

    #[test]
    fn a_scope_filter_receives_the_matching_mode() {
        let builder = QueryBuilder::<FakeQuery>::new()
            .allow_scope_filter("popular", Scope)
            .allow_partial_filter("popular");
        let plan = builder.resolve(&params("filter[popular]=a")).unwrap();

        let mut ctx = FakeQuery::default();
        builder.apply_custom_handlers(&mut ctx, &plan).unwrap();
        assert_eq!(ctx.calls, ["popular:a:partial"]);
    }

    #[test]
    fn a_scope_filter_keeps_the_matching_mode_it_was_registered_with() {
        let builder = QueryBuilder::<FakeQuery>::new()
            .allow_partial_filter("popular")
            .allow_scope_filter("popular", Scope);
        let plan = builder.resolve(&params("filter[popular]=a")).unwrap();

        let mut ctx = FakeQuery::default();
        builder.apply_custom_handlers(&mut ctx, &plan).unwrap();
        assert_eq!(ctx.calls, ["popular:a:partial"]);
    }

    #[test]
    fn a_scope_filter_validates_the_values_during_resolve() {
        struct Validated;
        impl ScopeHandler<FakeQuery> for Validated {
            fn validate(&self, field: &str, values: &[String]) -> Result<(), QueryBuilderError> {
                if values.iter().any(|value| value == "bad") {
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
                _ctx: &mut FakeQuery,
                _field: &str,
                _values: &[String],
                _mode: FilterMatchMode,
            ) -> Result<(), QueryBuilderError> {
                Ok(())
            }
        }

        let err = QueryBuilder::<FakeQuery>::new()
            .allow_scope_filter("popular", Validated)
            .resolve(&params("filter[popular]=bad"))
            .err()
            .unwrap();
        assert!(matches!(err, QueryBuilderError::InvalidFilterValue { .. }));
    }

    #[test]
    fn a_scope_filter_of_a_relation_is_rejected() {
        let err = QueryBuilder::<FakeQuery>::new()
            .allow_scope_filter("posts.title", Scope)
            .allow_relation_filter("posts.title")
            .resolve(&params("filter[posts.title]=x"))
            .err()
            .unwrap();
        assert!(matches!(err, QueryBuilderError::MalformedQuery(_)));
    }

    #[test]
    fn a_scope_filter_cannot_be_a_group_member() {
        let err = QueryBuilder::<FakeQuery>::new()
            .allow_scope_filter("popular", Scope)
            .allow_filter_group("q", FilterGroup::or(["popular"]))
            .resolve(&params("filter[q]=x"))
            .err()
            .unwrap();
        assert!(matches!(err, QueryBuilderError::MalformedQuery(_)));
    }

    // #43
    fn trashed_mode(plan: &ResolvedQueryPlan<FakeQuery>) -> Option<TrashedMode> {
        match plan.filters.first()?.mode {
            FilterMode::Trashed(mode) => Some(mode),
            _ => None,
        }
    }

    #[test]
    fn a_trashed_filter_resolves_the_mode_the_client_sent() {
        for (value, expected) in [
            ("with", TrashedMode::With),
            ("only", TrashedMode::Only),
            ("without", TrashedMode::Without),
        ] {
            let plan = QueryBuilder::<FakeQuery>::new()
                .allow_trashed_filter("trashed")
                .resolve(&params(&format!("filter[trashed]={value}")))
                .unwrap();

            assert_eq!(trashed_mode(&plan), Some(expected));
        }
    }

    #[test]
    fn a_trashed_filter_rejects_an_unknown_value() {
        let err = QueryBuilder::<FakeQuery>::new()
            .allow_trashed_filter("trashed")
            .resolve(&params("filter[trashed]=maybe"))
            .err()
            .unwrap();
        assert!(matches!(err, QueryBuilderError::InvalidFilterValue { .. }));
    }

    #[test]
    fn a_trashed_filter_rejects_several_values() {
        let err = QueryBuilder::<FakeQuery>::new()
            .allow_trashed_filter("trashed")
            .resolve(&params("filter[trashed]=with,only"))
            .err()
            .unwrap();
        assert!(matches!(err, QueryBuilderError::InvalidFilterValue { .. }));
    }

    #[test]
    fn a_trashed_filter_that_is_absent_is_not_applied() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_trashed_filter("trashed")
            .resolve(&params(""))
            .unwrap();

        assert!(plan.filters.is_empty());
    }

    #[test]
    fn a_trashed_filter_of_a_relation_is_rejected() {
        let err = QueryBuilder::<FakeQuery>::new()
            .allow_trashed_filter("posts.trashed")
            .allow_relation_filter("posts.trashed")
            .resolve(&params("filter[posts.trashed]=with"))
            .err()
            .unwrap();
        assert!(matches!(err, QueryBuilderError::MalformedQuery(_)));
    }

    #[test]
    fn a_trashed_filter_cannot_be_a_group_member() {
        let err = QueryBuilder::<FakeQuery>::new()
            .allow_trashed_filter("trashed")
            .allow_filter_group("q", FilterGroup::or(["trashed"]))
            .resolve(&params("filter[q]=with"))
            .err()
            .unwrap();
        assert!(matches!(err, QueryBuilderError::MalformedQuery(_)));
    }

    // #44
    #[test]
    fn a_filter_with_an_alias_resolves_to_the_internal_name() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_filter_with_alias("q", "search")
            .resolve(&params("filter[q]=x"))
            .unwrap();

        assert_eq!(plan.filters[0].field, "search");
        assert_eq!(plan.filters[0].values, ["x"]);
    }

    #[test]
    fn an_unknown_public_name_is_still_a_disallowed_filter() {
        let err = QueryBuilder::<FakeQuery>::new()
            .allow_filter_with_alias("q", "search")
            .resolve(&params("filter[unknown]=x"))
            .err()
            .unwrap();
        assert_eq!(err, QueryBuilderError::DisallowedFilter("unknown".into()));
    }

    #[test]
    fn the_alias_survives_a_later_mode_registration() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_filter_with_alias("q", "search")
            .allow_partial_filter("q")
            .resolve(&params("filter[q]=x"))
            .unwrap();

        assert_eq!(plan.filters[0].field, "search");
        assert!(matches!(plan.filters[0].mode, FilterMode::Partial));
    }

    #[test]
    fn a_group_member_with_an_alias_uses_the_internal_name() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_filter_with_alias("q", "search")
            .allow_filter_group("g", FilterGroup::or(["q"]))
            .resolve(&params("filter[g]=x"))
            .unwrap();

        assert_eq!(plan.groups[0].members[0].field, "search");
    }

    // #45
    #[test]
    fn a_filter_that_is_not_nullable_rejects_an_empty_value() {
        let err = QueryBuilder::<FakeQuery>::new()
            .allow_filter("status")
            .resolve(&params("filter[status]="))
            .err()
            .unwrap();
        assert!(matches!(err, QueryBuilderError::MalformedQuery(_)));
    }

    #[test]
    fn a_nullable_filter_accepts_an_empty_value() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_nullable_filter("status")
            .resolve(&params("filter[status]="))
            .unwrap();

        assert_eq!(plan.filters.len(), 1);
        assert_eq!(plan.filters[0].values, [""]);
    }

    #[test]
    fn a_nullable_filter_keeps_the_flag_when_the_mode_changes() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_nullable_filter("status")
            .allow_partial_filter("status")
            .resolve(&params("filter[status]="))
            .unwrap();

        assert_eq!(plan.filters[0].values, [""]);
        assert!(matches!(plan.filters[0].mode, FilterMode::Partial));
    }

    #[test]
    fn a_nullable_filter_reaches_the_handler() {
        struct Handler;
        impl FilterHandler<FakeQuery> for Handler {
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

        let builder = QueryBuilder::<FakeQuery>::new()
            .allow_nullable_filter("status")
            .allow_custom_filter("status", Handler);
        let plan = builder.resolve(&params("filter[status]=")).unwrap();

        let mut ctx = FakeQuery::default();
        builder.apply_custom_handlers(&mut ctx, &plan).unwrap();
        assert_eq!(ctx.calls, ["status="]);
    }

    // #46
    #[test]
    fn an_aggregate_include_is_resolved_with_its_kind() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_sum_include("posts")
            .allow_max_include("comments")
            .resolve(&params("include=postsSum,commentsMax"))
            .unwrap();

        assert_eq!(plan.includes.len(), 2);
        assert_eq!(plan.includes[0].segments(), ["posts"]);
        assert_eq!(
            plan.includes[0].kind(),
            IncludeKind::Aggregate(Aggregate::Sum)
        );
        assert_eq!(plan.includes[1].segments(), ["comments"]);
        assert_eq!(
            plan.includes[1].kind(),
            IncludeKind::Aggregate(Aggregate::Max)
        );
    }

    #[test]
    fn an_unregistered_aggregate_is_a_disallowed_include() {
        let err = QueryBuilder::<FakeQuery>::new()
            .allow_sum_include("posts")
            .resolve(&params("include=postsMax"))
            .err()
            .unwrap();
        assert_eq!(err, QueryBuilderError::DisallowedInclude("postsMax".into()));
    }

    // #47
    #[test]
    fn a_custom_include_is_resolved_with_its_kind() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_custom_include("postsTotal")
            .resolve(&params("include=postsTotal"))
            .unwrap();

        assert_eq!(plan.includes.len(), 1);
        assert_eq!(plan.includes[0].segments(), ["postsTotal"]);
        assert_eq!(plan.includes[0].kind(), IncludeKind::Custom);
    }

    #[test]
    fn an_unknown_include_is_still_a_disallowed_include() {
        let err = QueryBuilder::<FakeQuery>::new()
            .allow_custom_include("postsTotal")
            .resolve(&params("include=postsOther"))
            .err()
            .unwrap();
        assert_eq!(
            err,
            QueryBuilderError::DisallowedInclude("postsOther".into())
        );
    }

    #[test]
    fn a_relation_filter_with_an_alias_keeps_the_relation_path() {
        let plan = QueryBuilder::<FakeQuery>::new()
            .allow_relation_filter("posts.title")
            .allow_filter_with_alias("posts.title", "post_title")
            .resolve(&params("filter[posts.title]=x"))
            .unwrap();

        let relation = plan.filters[0].relation.as_ref().unwrap();
        assert_eq!(relation, &["posts"]);
        assert_eq!(plan.filters[0].field, "post_title");
    }
}
