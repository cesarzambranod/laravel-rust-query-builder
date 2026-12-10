# Changelog

## 0.8.0 - 2026-12-10

### Added

- Scope filters: `QueryBuilder::allow_scope_filter` registers a filter whose handler receives the
  values the client sent and the matching of the filter, so one handler can serve an exact and a
  partial scope. It is the counterpart of spatie/laravel-query-builder's `AllowedFilter::scope`.
  The scope is applied by the adapters like a custom filter, and it cannot be scoped to a
  relation nor be a member of a filter group.
- Soft-delete filters: `QueryBuilder::allow_trashed_filter` chooses the deleted rows:
  `filter[trashed]=with` keeps the deleted rows and the rows that are not, `only` keeps only the
  deleted ones and `without` keeps only the rows that are not deleted. The core resolves the
  value into a `TrashedMode` and validates it: an unknown value or several values are an
  `InvalidFilterValue`. The application owns the soft-delete column: the adapters ask the column
  map for it with `trashed_column`, and a map without one rejects the filter instead of running
  the query without it.
- Filter aliases: `QueryBuilder::allow_filter_with_alias` registers a filter under a public name
  and resolves it to an internal one. The client sends the public name and the plan carries the
  internal name, so the integrations map it without knowing the public one.
- Nullable filters: `QueryBuilder::allow_nullable_filter` registers a filter that accepts an
  empty value: the empty value reaches the plan and the handler like any other value, so the
  application decides what it means. A filter that did not opt in still rejects an empty value
  with a `MalformedQuery`.
- Aggregate includes: `allow_sum_include`, `allow_max_include`, `allow_min_include` and
  `allow_avg_include` project the aggregate of a relation next to the root row
  (`include=postsSum` and friends). The SeaORM adapter projects it with the Laravel alias
  (`posts_sum`, `posts_max`, `posts_min` and `posts_avg`) and the Laravel Rust adapter hands it
  to the relation map, which applies it with the typed relations.
- Custom includes: `QueryBuilder::allow_custom_include` registers an include that the
  application resolves itself (`include=postsTotal`). The SeaORM adapter hands the select and the
  name of the include to the relation map; the Laravel Rust adapter hands the query and the path
  of the include.

### Changed

- The parser keeps the empty value of a filter and the builder decides whether the filter accepts
  it: the allowlist is what knows it, the same reason the value splitting moved to the builder in
  0.7.0.
- `FilterMode` has two new variants: `Scope`, with the handler and the matching, and `Trashed`,
  with the resolved mode. The matches of the crate that were exhaustive over `FilterMode` need a
  new arm.
- `RelationFilterMode` is now an alias of `FilterMatchMode`, the matching shared with the scope
  filters. The name keeps working.
- The `ColumnMap` traits of both adapters have a `trashed_column` method, with a default of
  `None`: an entity without soft deletes has no trashed filter.
- The `RelationMap` trait of SeaORM has an `aggregate_subquery` method and a `custom_include`
  method, and the `RelationMap` trait of Laravel Rust has an `include_aggregate` method and an
  `include_custom` method. All four have a default of `None`, so the existing implementations keep
  working.
- The plan carries the internal name of an aliased filter in `AppliedFilter::field`, and the
  internal name of a group member in `FilterGroupMember::field`.

## 0.7.0 - 2026-12-10

### Added

- Configurable query parameter names: `ParseOptions` renames the `filter`, `sort`, `include`,
  `fields` and `page` parameters, and `RawQueryParams::parse_with` / `from_pairs_with` read them.
  The bracket notation is derived from the name, so the filter named `f` is read as
  `f[name]=value`. The parameters that do not match the configured names are ignored.
- Configurable value delimiter: `QueryBuilder::value_delimiter` sets the delimiter that splits
  the values of the filters and `QueryBuilder::allow_filter_with_delimiter` overrides it for
  one filter. A delimiter of `None` disables the splitting, so a value that contains commas
  stays whole. The default delimiter is still a comma.
- Required filters: `QueryBuilder::allow_required_filter` marks a filter as mandatory. When the
  request does not contain it, the resolution fails with the new `MissingRequiredFilter` error,
  which names the filter. This is an own extension, not parity with Spatie, which has no
  `required()` filter.
- Filter groups: `QueryBuilder::allow_filter_group` registers a group of allowed filters that
  the client addresses with one parameter (`filter[q]=John`). `FilterGroup::or` and
  `FilterGroup::and` decide how the members are combined. The plan carries the groups and their
  conjunction; the SeaORM adapter builds nested `Condition::any` / `Condition::all` and the
  Laravel Rust adapter builds `any()` / `all()` of conditions.
- Relation-scoped filters: `QueryBuilder::allow_relation_filter` registers a filter that
  is scoped to a relation, such as `filter[posts.title]`, which keeps the root rows that have a
  related row matching the values. The core splits the name into a relation path and a column,
  the SeaORM adapter applies it as a correlated `EXISTS` through the new `RelationFilterMap`, and
  the Laravel Rust adapter applies it with `has_where` through the `RelationMap`. The request
  name never becomes an identifier. The relation scope is opt-in: a filter registered only with
  `allow_filter` keeps its whole name, dots included, so a root column called `author.name` is
  still a root column.
- Relation field projection in SeaORM: `relation_fields` returns the fields selected for a
  relation and rejects the request when the relation is not included in the plan, instead of
  ignoring the fields silently. `relation_select` builds the statement that loads the relation
  with only the projected columns; SeaORM's `LoaderTrait` accepts it as the relation
  statement.
- A parity matrix with spatie/laravel-query-builder 7.3.10 in the README, with the status of
  every topic and the issue that follows each gap.
- The `*_with` variants of the HTTP and Laravel Rust helpers take the `ParseOptions`:
  `integrations::http::params_from_pairs_with`, `integrations::http::resolve_pairs_with`,
  `integrations::laravel::params_from_pairs_with` and `integrations::laravel::resolve_pairs_with`.

### Changed

- The parser keeps the raw value of a filter and the builder splits it when it resolves the
  plan, because the delimiter is configured per filter. The values of the resolved plan do not
  change.
- `AppliedFilter` carries the `relation` it is scoped to, and `ResolvedQueryPlan` carries the
  `groups` of the request.
- Registering the mode of a filter no longer drops its default value, its ignored values or
  its delimiter.
- The README documents that Laravel Rust cannot project the fields of a relation, because
  `Builder<Model>` does not expose `select`.
- The root adapters reject a plan that holds relation filters instead of applying the root
  filters alone: `apply_plan` and `apply_filters_and_sorts` (SeaORM) and
  `apply_filters_and_sorts` (Laravel Rust) return a `MalformedQuery`. The new
  `apply_plan_with_relations` (SeaORM) and `apply_filters_and_sorts_with_relations` (Laravel
  Rust) apply the root filters, the relation filters, the sorts, the fields and the pagination
  together.

### Fixed

- A required filter whose values are all ignored no longer disappears from the plan: the
  resolution fails with `MissingRequiredFilter`, because the client sent the parameter and the
  request cannot be answered without it.
- A name that is registered both as a filter and as a filter group is a `MalformedQuery`
  instead of an ambiguity resolved by the order of the allowlists.
- The relation path of a relation filter rejects empty segments (`posts..title`) instead of
  building a path with an empty relation.
- `relation_fields` matches the include path exactly: the fields of `author.posts` require the
  include `author.posts`, not the include `author`.
- `relation_select` rejects a relation without fields instead of building a statement that
  selects nothing.
- The pagination error names the configured parameter (`p[size]`), not always `page[size]`.

## 0.6.1 - 2026-12-09

### Changed

- The `README.md` is now a task-oriented guide: quick start, filters and `LIKE` matching,
  pagination, includes (relations, counts and exists), the HTTP/SeaORM/Laravel Rust integrations
  and the mapping of `QueryBuilderError` to HTTP status codes. The broken Markdown blocks of the
  previous README were fixed and every core example is now a compiled doctest.

## 0.6.0 - 2026-12-09

### Added

- Comparison operators for filters: `FilterOperator` (`=`, `<>`, `<`, `<=`, `>`, `>=`),
  `FilterMode::Operator` and `QueryBuilder::allow_filter_with_operator`. The operator is
  registered by the application, never chosen by the client.
- The three partial matching modes are now distinguishable: `FilterMode::Partial`,
  `FilterMode::BeginsWith` and `FilterMode::EndsWith`, with `allow_begins_with_filter` and
  `allow_ends_with_filter`.
- Default and ignored filter values: `QueryBuilder::allow_filter_with_default` and
  `allow_filter_ignoring`. Ignored values are dropped with a strict comparison, and a filter
  whose values are all ignored is not applied.
- Count and exists includes: `IncludeKind`, `QueryBuilder::allow_count_include` and
  `allow_exists_include`, with the `include=postsCount`/`include=postsExists` request syntax.
- SeaORM `apply_includes` and the `RelationMap` trait, to project the count and the exists
  subqueries with the Laravel aliases (`comments_count`, `comments_exists`).
- Laravel Rust `RelationMap::include_count` and `include_exists`, mapped to `with_count` and
  `with_exists`.

### Changed

- Partial filters are case insensitive and escape the `LIKE` metacharacters (\`, `%` and `_`),
  like spatie/laravel-query-builder. The SeaORM adapter emits
  `LOWER(column) LIKE LOWER(?) ESCAPE '\\'`; the Laravel Rust adapter already escaped and
  lowered them.
- The `begins_with` and `ends_with` modes are case insensitive and escaped in both adapters.
- `!=` with several values is a `NOT IN` in SeaORM and a `NOT (IN (...))` in Laravel Rust, the
  predicate its query builder exposes.

## 0.5.1 - 2026-12-09

### Fixed

- Pagination values that no SQL engine can represent are rejected by the core: a page number whose
  resulting offset, or a page size, above `i64::MAX` now fails with `InvalidPaginationValue`
  instead of panicking inside the database driver (`TryFromIntError(PosOverflow)`).
- The SeaORM and Laravel Rust adapters clamp `LIMIT`/`OFFSET` to `i64::MAX`, so a plan built by
  hand (outside the builder) can no longer panic the driver.
- `default_page_size` is capped by `max_page_size`: a server-side default above the cap no longer
  makes every paginated request fail. A client-supplied `page[size]` above the cap is still
  rejected.
- Unknown `page[...]` keys are reported as `MalformedQuery` whatever their value is, instead of
  `InvalidPaginationValue`.

## 0.5.0 - 2026-12-09

### Added

- Typed pagination via `page[number]` and `page[size]`; `RawQueryParams` exposes `PageRequest`
  with values validated as positive integers.
- `QueryBuilder::allow_pagination`, `default_page_size` and `max_page_size`; pagination stays
  denied by default.
- `ResolvedQueryPlan::pagination` (`ResolvedPagination` with `page`, `per_page` and `offset()`).
- SeaORM `apply_pagination` and `LIMIT`/`OFFSET` support in `apply_plan`.
- Laravel Rust `apply_pagination` using `Builder::limit`/`offset`.
- `DisallowedPagination` and `InvalidPaginationValue` errors.

## 0.4.1 - 2026-12-09

### Changed

- Added crate metadata (`repository`, `homepage`, `documentation`, `readme`, `keywords`,
  `categories`) so the crates.io and docs.rs pages link back to the project.

## 0.4.0 - 2026-12-09

### Changed

- `DisallowedField` now carries the optional resource (`None` for root, `Some("posts")` for
  `fields[posts]`) so applications can return precise 400 responses.
- SeaORM reports allowlisted columns without a `ColumnMap` entry as `UnmappedColumn` instead of
  `MalformedQuery`, with the failing operation (filter, sort, root field selection or include).
- Laravel Rust column mappings use the same `UnmappedColumn` error; missing `RelationMap`
  entries remain `MalformedQuery`.
- Duplicate includes and fields are de-duplicated keeping the first occurrence in request order.

### Breaking

- `DisallowedField` changed from a tuple variant to a struct variant.

## 0.3.0 - 2026-12-06

### Added

- Helpers to inspect root/depth includes and fields per resource in `ResolvedQueryPlan`.
- SeaORM `include_column` helper for explicitly mapping an include's root segment.
- Optional Laravel Rust 0.2.0 adapter for strict request parsing, explicitly mapped filters and
  sorts, and typed relation includes. Applications choose their database driver.
