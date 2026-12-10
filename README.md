# laravel-rust-query-builder

Build validated, allowlist-driven queries from HTTP query strings in Rust.

This crate takes the query string of a request (`?filter[status]=active&sort=-created_at&page[number]=2`),
checks every filter, sort, include and field against the allowlists **you** registered, and returns
a typed `ResolvedQueryPlan` that your integration applies.

The rule is simple: **the client sends values, your code decides columns**. Nothing that arrives in
the query string is ever used to build a column name or a SQL fragment.

Inspired by [spatie/laravel-query-builder](https://github.com/spatie/laravel-query-builder).

- **Deny by default.** A filter, sort, include or field you did not register is an error, not a
  silently ignored parameter.
- **The core has no HTTP, SQL or ORM.** It parses and validates; the adapters apply.
- **Only two required dependencies:** `form_urlencoded` and `thiserror`.

## Installation

```toml
[dependencies]
laravel-rust-query-builder = "0.8"
```

The optional adapters are behind features:

```toml
# SeaORM
laravel-rust-query-builder = { version = "0.8", features = ["sea-orm"] }
sea-orm = "1"

# Laravel Rust
laravel-rust-query-builder = { version = "0.8", features = ["laravel-rust"] }
laravel-rust = { version = "=0.2.0", features = ["database-postgres"] }
```

The `laravel-rust` feature needs a database driver on **your** `laravel-rust` dependency:
`database-postgres`, `database-mysql` or `database-sqlite`.

## Quick Start

A request arrives at your handler, you register what the client may ask for, and you get back a
plan you can apply:

```rust
use laravel_rust_query_builder::{QueryBuilder, RawQueryParams, SortDirection};

# fn main() -> Result<(), Box<dyn std::error::Error>> {
// The query string the client sent.
let raw = RawQueryParams::parse(
    "filter[status]=active&filter[title]=rust&sort=-created_at&page[number]=2&page[size]=15",
)?;

// The allowlist: what this endpoint accepts.
let plan = QueryBuilder::<()>::new()
    .allow_filter("status")          // exact match
    .allow_partial_filter("title")   // partial match (LIKE %value%)
    .allow_sort("created_at")
    .allow_pagination()
    .default_page_size(20)
    .max_page_size(50)
    .resolve(&raw)?;

assert_eq!(plan.filters[0].field, "status");
assert_eq!(plan.filters[1].field, "title");
assert_eq!(plan.sorts[0].field, "created_at");
assert_eq!(plan.sorts[0].direction, SortDirection::Desc);

let page = match plan.pagination {
    Some(page) => page,
    None => return Err("pagination was enabled".into()),
};
assert_eq!((page.page, page.per_page), (2, 15));
assert_eq!(page.offset(), 15);
# Ok(()) }
```

`RawQueryParams::parse` accepts a raw query string with or without the leading `?`.

Three pieces make up the whole flow:

| Step | Type | What it does |
| --- | --- | --- |
| 1. Parse | `RawQueryParams` | Groups the query string into `filter[]`, `sort`, `include`, `fields[]` and `page[]`; the filter values stay raw |
| 2. Validate | `QueryBuilder<Ctx>` | Checks every name against the allowlists and rejects the rest |
| 3. Apply | `ResolvedQueryPlan<Ctx>` | Typed result: your adapter (or your own code) turns it into a query |

## Query string syntax

| Parameter | Example | Meaning |
| --- | --- | --- |
| `filter[name]` | `filter[status]=active` | Exact match by default. Several values: `filter[status]=active,pending` |
| `sort` | `sort=-created_at` | `-` means descending. Several: `sort=id,-created_at` |
| `include` | `include=posts.comments` | Eager-load a relation. `include=postsCount` counts it, `include=postsExists` checks it |
| `fields[resource]` | `fields[posts]=id,title` | Select fields of a relation. `fields=id,title` selects root fields |
| `page[number]` | `page[number]=2` | 1-based page number |
| `page[size]` | `page[size]=15` | Rows per page, capped by `max_page_size` |

## Configuration

The parameter names are configurable, so the query string can coexist with the other
parameters of your API. The bracket notation is derived from the name: the filter named `f`
is read as `f[name]=value`.

```rust
use laravel_rust_query_builder::{ParseOptions, QueryBuilder, RawQueryParams, SortDirection};

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let options = ParseOptions::default()
    .with_filter("f")
    .with_sort("s")
    .with_include("i")
    .with_fields("fl")
    .with_page("p");

let raw = RawQueryParams::parse_with("f[status]=active&s=-id", &options)?;
assert_eq!(raw.filters.get("status").unwrap(), &["active".to_string()]);

let plan = QueryBuilder::<()>::new()
    .allow_filter("status")
    .allow_sort("id")
    .resolve(&raw)?;

assert_eq!(plan.filters[0].field, "status");
assert_eq!(plan.sorts[0].direction, SortDirection::Desc);
# Ok(()) }
```

The parameters that do not match the configured names are ignored, exactly as the unknown
parameters are with the default names.

## Filters

Every filter is registered by name. The client cannot invent one.

### Exact match (default)

`allow_filter("status")` compares the values with `=`. With one value it is `col = value`; with
several it is `col IN (...)`.

```rust
use laravel_rust_query_builder::QueryBuilder;

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let plan = QueryBuilder::<()>::new()
    .allow_filter("status")
    .resolve_str("filter[status]=active,pending")?;

assert_eq!(plan.filters[0].field, "status");
assert_eq!(plan.filters[0].values, ["active", "pending"]);
# Ok(()) }
```

### Partial match (`LIKE`)

`allow_partial_filter("title")` matches anywhere in the column (`LIKE '%value%'`).

```rust
use laravel_rust_query_builder::{FilterMode, QueryBuilder};

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let plan = QueryBuilder::<()>::new()
    .allow_partial_filter("title")
    .resolve_str("filter[title]=rust")?;

assert!(matches!(&plan.filters[0].mode, FilterMode::Partial));
assert_eq!(plan.filters[0].values, ["rust"]);
// Partial filters have no comparison operator.
assert_eq!(plan.filters[0].operator(), None);
# Ok(()) }
```

Two anchored variants exist for the common cases:

```rust
use laravel_rust_query_builder::{FilterMode, QueryBuilder};

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let plan = QueryBuilder::<()>::new()
    .allow_begins_with_filter("name")   // LIKE 'value%'
    .allow_ends_with_filter("slug")     // LIKE '%value'
    .resolve_str("filter[name]=jo&filter[slug]=hn")?;

assert!(matches!(&plan.filters[0].mode, FilterMode::BeginsWith));
assert!(matches!(&plan.filters[1].mode, FilterMode::EndsWith));
# Ok(()) }
```

### How the `LIKE` patterns are built

Partial matching is **case insensitive** and the wildcards of the client value are **escaped**:

- The pattern is built as a *bound value*, never as SQL text.
- The characters `\`, `%` and `_` are escaped with `\`, so a client sending `50%` searches
  for the literal text `50%` and cannot widen the match.
- The SeaORM adapter emits `LOWER(column) LIKE LOWER(?) ESCAPE '\\'`; the Laravel Rust adapter
  uses its own escaped and case insensitive `contains`, `starts_with` and `ends_with`.

```rust
use laravel_rust_query_builder::QueryBuilder;

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let plan = QueryBuilder::<()>::new()
    .allow_partial_filter("title")
    .resolve_str("filter[title]=100%_off")?;

// The value is kept verbatim: the adapter escapes it when it builds the pattern.
assert_eq!(plan.filters[0].values, ["100%_off"]);
# Ok(()) }
```

### Comparison operators

The **application** registers the operator, never the client. `FilterOperator` covers `=`,
`<>`, `<`, `<=`, `>` and `>=`.

```rust
use laravel_rust_query_builder::{FilterOperator, QueryBuilder};

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let plan = QueryBuilder::<()>::new()
    .allow_filter_with_operator("salary", FilterOperator::GreaterThanOrEqual)
    .allow_filter_with_operator("age", FilterOperator::NotEqual)
    .resolve_str("filter[salary]=300&filter[age]=30")?;

assert_eq!(plan.filters[0].operator(), Some(FilterOperator::NotEqual));
assert_eq!(plan.filters[1].operator(), Some(FilterOperator::GreaterThanOrEqual));
# Ok(()) }
```

With several values, `<>` becomes a `NOT IN` in SeaORM and a `NOT (IN (...))` in Laravel Rust.
The comparison operators `<`, `<=`, `>` and `>=` combine the values with `AND`.

### Default values

`allow_filter_with_default` applies a value when the client omits the filter. A value sent by the
client always wins over the default.

```rust
use laravel_rust_query_builder::QueryBuilder;

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let builder = QueryBuilder::<()>::new().allow_filter_with_default("status", "active");

let without = builder.resolve_str("")?;
assert_eq!(without.filters[0].values, ["active"]);

let with = builder.resolve_str("filter[status]=pending")?;
assert_eq!(with.filters[0].values, ["pending"]);
# Ok(()) }
```

### Ignored values

`allow_filter_ignoring` drops the given values, so `?filter[kind]=all` does not filter at all.
The comparison is strict: only the exact registered values are dropped. When every value of a
filter is ignored, the filter is not applied at all.

```rust
use laravel_rust_query_builder::QueryBuilder;

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let builder = QueryBuilder::<()>::new().allow_filter_ignoring("kind", ["all"]);

let mixed = builder.resolve_str("filter[kind]=all,post")?;
assert_eq!(mixed.filters[0].values, ["post"]);

let ignored = builder.resolve_str("filter[kind]=all")?;
assert!(ignored.filters.is_empty());
# Ok(()) }
```

### Value delimiter

The values of a filter are separated by a comma. The delimiter is configurable, globally or
for one filter, and the splitting can be disabled so a value that contains commas stays
whole.

```rust
use laravel_rust_query_builder::QueryBuilder;

# fn main() -> Result<(), Box<dyn std::error::Error>> {
// The global delimiter replaces the comma.
let plan = QueryBuilder::<()>::new()
    .allow_filter("voltage")
    .value_delimiter(Some('|'))
    .resolve_str("filter[voltage]=12,4V|4,7V")?;
assert_eq!(plan.filters[0].values, ["12,4V", "4,7V"]);

// One filter can override the global delimiter.
let plan = QueryBuilder::<()>::new()
    .allow_filter("voltage")
    .value_delimiter(Some(';'))
    .allow_filter_with_delimiter("voltage", '|')
    .resolve_str("filter[voltage]=12,4V|4,7V")?;
assert_eq!(plan.filters[0].values, ["12,4V", "4,7V"]);

// Without a delimiter the value is used as it is.
let plan = QueryBuilder::<()>::new()
    .allow_filter("name")
    .value_delimiter(None)
    .resolve_str("filter[name]=a,b")?;
assert_eq!(plan.filters[0].values, ["a,b"]);
# Ok(()) }
```

The delimiter only applies to the filter values: the sorts, the includes and the fields are
always separated by commas. A filter group uses the **global** delimiter: the per-filter one
does not apply to a group, because the group is not a filter of its own.

### Filter groups

A group addresses several filters with one parameter. The members keep the mode they were
registered with, and the group decides how they are combined.

```rust
use laravel_rust_query_builder::{FilterGroup, QueryBuilder};

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let plan = QueryBuilder::<()>::new()
    .allow_partial_filter("first_name")
    .allow_partial_filter("last_name")
    .allow_filter_group("q", FilterGroup::or(["first_name", "last_name"]))
    .resolve_str("filter[q]=John")?;

assert_eq!(plan.groups[0].name, "q");
assert_eq!(plan.groups[0].values, ["John"]);
assert_eq!(plan.groups[0].members.len(), 2);
# Ok(()) }
```

The SeaORM adapter builds `(a OR b)` for an OR group and `(a AND b)` for an AND group; the
Laravel Rust adapter builds the same conditions with `any()` and `all()`. The groups are
combined with each other with `AND`.

The values of a group are split with the global delimiter (`value_delimiter`), not with the
per-filter one: `allow_filter_with_delimiter` applies to a filter, and a group is not a filter.

The members must be allowed filters of their own: a member that is not allowed is a
`DisallowedFilter`. A member with a custom handler cannot take part in a group, because a
custom handler mutates the query instead of building a condition.

### Relation-scoped filters

A filter scoped to a relation keeps the root rows that have a related row matching the
values: `filter[posts.title]=hello` keeps the posts that have a related row whose title is
`hello`.

```rust
use laravel_rust_query_builder::QueryBuilder;

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let plan = QueryBuilder::<()>::new()
    .allow_relation_filter("posts.title")
    .resolve_str("filter[posts.title]=hello")?;

assert_eq!(plan.filters[0].column(), "title");
assert_eq!(plan.filters[0].relation.as_ref().unwrap()[0], "posts");
# Ok(()) }
```

The relation scope is **opt-in**: only `allow_relation_filter` gives a filter a relation path.
A filter registered with `allow_filter` keeps its whole name, dots included, so
`allow_filter("author.name")` filters a root column called `author.name` and
`plan.filters[0].column()` returns `author.name`. A relation filter must carry a relation path:
`allow_relation_filter("title")` is a `MalformedQuery` when the request is resolved.

The name never becomes an identifier: the application owns the relation. The SeaORM adapter
applies the filter as a correlated `EXISTS` through `RelationFilterMap`, and the Laravel Rust
adapter applies it with `has_where` through the `RelationMap`. The root adapters
(`apply_plan`, `apply_filters_and_sorts`) **reject** a plan that holds relation filters instead of
running the query without them: use `apply_plan_with_relations` or
`apply_filters_and_sorts_with_relations` for those.

### Required filters

A required filter must be present in the request. This is an **own extension**, not parity
with Spatie: `spatie/laravel-query-builder` 7.3.10 has no `required()` filter.

```rust
use laravel_rust_query_builder::{QueryBuilder, QueryBuilderError};

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let builder = QueryBuilder::<()>::new().allow_required_filter("tenant");

let err = builder.resolve_str("").err().unwrap();
assert_eq!(err, QueryBuilderError::MissingRequiredFilter("tenant".into()));

let plan = builder.resolve_str("filter[tenant]=acme")?;
assert_eq!(plan.filters[0].values, ["acme"]);
# Ok(()) }
```

### Scope filters

A scope filter hands the values the client sent to the application, which builds the condition. It
is the counterpart of spatie/laravel-query-builder's `AllowedFilter::scope`: the scope is
registered under a name and the handler decides what the values mean.

```rust
use laravel_rust_query_builder::{FilterMatchMode, QueryBuilder, QueryBuilderError, ScopeHandler};

struct Popular;

impl ScopeHandler<()> for Popular {
    fn apply(
        &self,
        _ctx: &mut (),
        _field: &str,
        values: &[String],
        _mode: FilterMatchMode,
    ) -> Result<(), QueryBuilderError> {
        // The application builds the condition with the values it received.
        Ok(())
    }
}

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let plan = QueryBuilder::<()>::new()
    .allow_scope_filter("popular", Popular)
    .resolve_str("filter[popular]=active")?;

assert_eq!(plan.filters[0].values, ["active"]);
# Ok(()) }
```

The handler receives the values **and** the matching of the filter, so one handler can serve an
exact and a partial scope: register the matching with `allow_partial_filter` (or another
matching mode) and the handler receives `FilterMatchMode::Partial`. Registering a matching keeps
the handler; registering a custom filter replaces the scope.

The scope is applied by the adapters like a custom filter. It cannot be scoped to a relation nor
be a member of a filter group: both are a `MalformedQuery`, because the scope builds the
condition of the root resource itself.

### Soft-delete filters

A soft-delete filter chooses the deleted rows: `filter[trashed]=with` keeps the deleted rows and
the rows that are not, `only` keeps only the deleted ones and `without` keeps only the rows that
are not deleted. It is the counterpart of spatie/laravel-query-builder's `AllowedFilter::trashed`.

```rust
use laravel_rust_query_builder::{FilterMode, QueryBuilder, TrashedMode};

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let plan = QueryBuilder::<()>::new()
    .allow_trashed_filter("trashed")
    .resolve_str("filter[trashed]=only")?;

let FilterMode::Trashed(mode) = plan.filters[0].mode else {
    return Err("the filter is not a soft-delete filter".into());
};
assert_eq!(mode, TrashedMode::Only);
# Ok(()) }
```

The value is validated during the resolution: an unknown value is an `InvalidFilterValue`, and so
is a filter with several values. Spatie falls back to the not-deleted rows for an unknown value;
the crate rejects it.

The application owns the soft-delete column: the adapters ask the column map for it
(`trashed_column`), and a map without one rejects the filter instead of running the query without
it.

### Filter aliases

A filter can be registered under a public name and resolved to an internal one: the client sends
the public name and the integration maps the internal one. It is the counterpart of the internal
name of spatie/laravel-query-builder.

```rust
use laravel_rust_query_builder::QueryBuilder;

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let plan = QueryBuilder::<()>::new()
    .allow_filter_with_alias("q", "search")
    .resolve_str("filter[q]=hello")?;

// The plan carries the internal name: the column map maps it.
assert_eq!(plan.filters[0].field, "search");
# Ok(()) }
```

The public name stays the only thing the client can send: a name that is not registered is a
`DisallowedFilter`. Registering a matching mode after the alias keeps it.

### Nullable filters

A filter that accepts an empty value opts in explicitly: `allow_nullable_filter` registers it, and
the empty value reaches the plan and the handler like any other value, so the application decides
what it means (a null column, an empty string, nothing at all).

```rust
use laravel_rust_query_builder::QueryBuilder;

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let plan = QueryBuilder::<()>::new()
    .allow_nullable_filter("name")
    .resolve_str("filter[name]=")?;

assert_eq!(plan.filters[0].values, [""]);
# Ok(()) }
```

The default stays strict: a filter that did not opt in rejects an empty value with a
`MalformedQuery`, because an empty value is never interpreted as "no filter". Spatie's
`AllowedFilter::nullable` has the same purpose, but the crate keeps the opt-in per filter
instead of changing the behaviour of every filter.

### Aggregate includes

An aggregate include projects the aggregate of a relation next to the root row: `include=postsSum`,
`include=postsMax`, `include=postsMin` and `include=postsAvg`.

```rust
use laravel_rust_query_builder::QueryBuilder;

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let plan = QueryBuilder::<()>::new()
    .allow_sum_include("posts")
    .resolve_str("include=postsSum")?;

assert_eq!(plan.includes[0].segments(), ["posts"]);
# Ok(()) }
```

The SeaORM adapter projects the aggregate with the Laravel alias (`posts_sum`, `posts_max`,
`posts_min` and `posts_avg`). The Laravel Rust adapter hands the aggregate to the relation map,
which applies it with the typed relations (`with_sum`, `with_max`, `with_min` and `with_avg`).

The aggregate belongs to the application: it knows the related entity and the column it sums.

### Custom includes

An include that the application resolves itself is registered with `allow_custom_include` and
requested by its name (`include=postsTotal`). It is the counterpart of the custom include of
spatie/laravel-query-builder.

```rust
use laravel_rust_query_builder::QueryBuilder;

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let plan = QueryBuilder::<()>::new()
    .allow_custom_include("postsTotal")
    .resolve_str("include=postsTotal")?;

assert_eq!(plan.includes[0].segments(), ["postsTotal"]);
# Ok(()) }
```

The SeaORM adapter hands the select and the name of the include to the relation map; the Laravel
Rust adapter hands the query and the path of the include. The requested name never becomes an
identifier: the allowlist stays the only source of names.

## Pagination

Pagination is **denied by default**: a request with `page[...]` fails until you enable it.

```rust
use laravel_rust_query_builder::{QueryBuilder, QueryBuilderError};

# fn main() -> Result<(), Box<dyn std::error::Error>> {
// Denied by default.
assert!(matches!(
    QueryBuilder::<()>::new().resolve_str("page[size]=10"),
    Err(QueryBuilderError::DisallowedPagination)
));

// Enabled: the client sends the page number and the size.
let plan = QueryBuilder::<()>::new()
    .allow_pagination()
    .default_page_size(20)
    .max_page_size(50)
    .resolve_str("page[number]=3&page[size]=25")?;

let page = match plan.pagination {
    Some(page) => page,
    None => return Err("pagination was enabled".into()),
};
assert_eq!((page.page, page.per_page), (3, 25));
assert_eq!(page.offset(), 50); // (3 - 1) * 25
# Ok(()) }
```

| Setting | Effect |
| --- | --- |
| `allow_pagination()` | Accepts `page[number]` and `page[size]`. Denied by default. |
| `default_page_size(n)` | Size used when the client omits `page[size]`. Also enables pagination. |
| `max_page_size(n)` | Cap for the size the client asks for. Also enables pagination. |

Rules worth knowing:

- `page[number]` defaults to `1`.
- When the client sends `page[number]` but no size and there is no default, the request is
  rejected (`page[size]` is required).
- A client size above `max_page_size` is rejected.
- A server-side `default_page_size` above `max_page_size` is capped by the maximum, so a
  misconfigured default cannot break every request.
- `page[number]` and `page[size]` must be positive integers written with brackets. `page=1`,
  `page[foo]=1`, `page[number]=0` and `page[size]=` are all rejected.
- A page size or offset that no SQL engine can represent (above `i64::MAX`) is rejected with
  `InvalidPaginationValue`, so no adapter can be handed a value that would panic the driver.

```rust
use laravel_rust_query_builder::{QueryBuilder, QueryBuilderError};

# fn main() -> Result<(), Box<dyn std::error::Error>> {
// The effective default is min(default_page_size, max_page_size).
let plan = QueryBuilder::<()>::new()
    .allow_pagination()
    .default_page_size(100)
    .max_page_size(50)
    .resolve_str("page[number]=2")?;
let page = match plan.pagination {
    Some(page) => page,
    None => return Err("pagination was enabled".into()),
};
assert_eq!(page.per_page, 50);
assert_eq!(page.offset(), 50);

// A client size above the cap is still rejected.
assert!(matches!(
    QueryBuilder::<()>::new()
        .allow_pagination()
        .max_page_size(50)
        .resolve_str("page[size]=51"),
    Err(QueryBuilderError::InvalidPaginationValue { parameter, .. }) if parameter == "page[size]"
));

// An offset no database could represent is rejected, never applied.
assert!(matches!(
    QueryBuilder::<()>::new()
        .allow_pagination()
        .resolve_str("page[number]=9223372036854775807&page[size]=2"),
    Err(QueryBuilderError::InvalidPaginationValue { parameter, .. }) if parameter == "page[number]"
));
# Ok(()) }
```

## Includes

Three kinds of include are available. All of them are allowlisted per path.

| Registration | Request | Result |
| --- | --- | --- |
| `allow_include("posts.comments")` | `include=posts.comments` | The relation is eager-loaded |
| `allow_count_include("comments")` | `include=commentsCount` | The count of the relation, projected next to the root row |
| `allow_exists_include("comments")` | `include=commentsExists` | Whether the relation has rows, projected next to the root row |

```rust
use laravel_rust_query_builder::{IncludeKind, QueryBuilder};

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let plan = QueryBuilder::<()>::new()
    .allow_include("posts.comments")
    .allow_count_include("comments")
    .allow_exists_include("comments")
    .resolve_str("include=posts.comments,commentsCount,commentsExists")?;

assert_eq!(plan.includes[0].segments().join("."), "posts.comments");
assert_eq!(plan.includes[0].kind(), IncludeKind::Relation);
assert_eq!(plan.includes[1].segments().join("."), "comments");
assert_eq!(plan.includes[1].kind(), IncludeKind::Count);
assert_eq!(plan.includes[2].kind(), IncludeKind::Exists);
# Ok(()) }
```

Notes:

- Include paths match **exactly**. Allowing `posts.comments` does not implicitly allow `posts`.
- Count and exists includes apply to **root relations only** (`postsCount`, not `posts.commentsCount`).
- The count/exists subquery belongs to your application: you know the related entity, the foreign
  key and the correlated column. The crate only projects it with the Laravel aliases
  (`comments_count`, `comments_exists`).
- `include=postsCount` is rejected with `DisallowedInclude` unless you registered the count.

## Integrations

### HTTP (no dependencies)

If your handler already exposes the query string as key/value pairs, use the dependency-free
helper:

```rust
use laravel_rust_query_builder::{integrations::http::resolve_pairs, QueryBuilder, SortDirection};

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let builder = QueryBuilder::<()>::new()
    .allow_filter("status")
    .allow_sort("id");

let pairs = vec![
    ("filter[status]".to_string(), "active".to_string()),
    ("sort".to_string(), "-id".to_string()),
];

let plan = resolve_pairs(&builder, &pairs)?;

assert_eq!(plan.filters[0].field, "status");
assert_eq!(plan.sorts[0].field, "id");
assert_eq!(plan.sorts[0].direction, SortDirection::Desc);
# Ok(()) }
```

`integrations::laravel::resolve_pairs` is the same helper for the pairs that Laravel Rust's Axum
extractor returns.

When the query string uses custom parameter names, use the `*_with` variants: they take the
[`ParseOptions`] and read `f[name]=value` for the filter named `f`.

```rust,ignore
use laravel_rust_query_builder::{integrations::http::resolve_pairs_with, ParseOptions, QueryBuilder};

let options = ParseOptions::default().with_filter("f").with_sort("s");
let builder = QueryBuilder::<()>::new().allow_filter("status").allow_sort("id");
let pairs = vec![
    ("f[status]".to_string(), "active".to_string()),
    ("s".to_string(), "-id".to_string()),
];

let plan = resolve_pairs_with(&builder, &pairs, &options)?;
```

### SeaORM

Enable the `sea-orm` feature and map the allowlisted names to real columns. The mapping is
explicit: no SQL string is ever built from a client-supplied name.

```rust,ignore
use laravel_rust_query_builder::integrations::sea_orm::{
    ColumnMap, RelationMap, apply_filters_and_sorts, apply_includes, apply_pagination, apply_plan,
};
use laravel_rust_query_builder::QueryBuilder;
use sea_orm::EntityTrait;

struct PostColumns;

impl ColumnMap for PostColumns {
    type Entity = post::Entity;

    fn column(&self, name: &str) -> Option<post::Column> {
        match name {
            "id" => Some(post::Column::Id),
            "status" => Some(post::Column::Status),
            "created_at" => Some(post::Column::CreatedAt),
            _ => None,
        }
    }
}

// The builder is typed with the select it produces.
let plan = QueryBuilder::<Select<post::Entity>>::new()
    .allow_filter("status")
    .allow_sort("created_at")
    .resolve(&raw)?;

// Filters and sorts only.
let select = apply_filters_and_sorts(post::Entity::find(), &plan, &PostColumns)?;

// Filters, sorts, root fields (fields=id,status) and LIMIT/OFFSET.
let select = apply_plan(post::Entity::find(), &plan, &PostColumns)?;

// Or only the limits.
let select = apply_pagination(select, &plan);
```

`apply_plan` and `apply_filters_and_sorts` **reject** a plan that holds relation filters: the root
column map does not know them, and running the query without them would return rows the client
filtered out. Use `apply_plan_with_relations` (root filters, relation filters, sorts, root fields
and pagination) or `apply_filters_and_sorts_with_relations` for those plans:

```rust,ignore
use laravel_rust_query_builder::integrations::sea_orm::{RelationFilterMap, apply_plan_with_relations};

// The application owns the relation: it resolves the related entity, the column and the
// correlation with the root row.
let select = apply_plan_with_relations(
    post::Entity::find(),
    &plan,
    &PostColumns,
    &PostRelationFilters,
)?;
```

A filter with a custom value type can be parsed before the select is touched, so a bad value never
leaves a half-mutated query:

```rust,ignore
use laravel_rust_query_builder::integrations::sea_orm::apply_typed_exact_filter_mut;

// Inside a FilterHandler<Select<post::Entity>>::apply(...)
apply_typed_exact_filter_mut(&mut select, post::Column::Id, "id", values, |v| {
    v.parse::<i32>().map_err(|e| e.to_string())
})?;
```

Count and exists includes are projected as correlated subqueries with the Laravel aliases:

```rust,ignore
use laravel_rust_query_builder::integrations::sea_orm::{RelationMap, apply_includes};
use sea_orm::sea_query::{BinOper, Expr, SelectStatement};

struct PostRelations;

impl RelationMap for PostRelations {
    fn count_subquery(&self, relation: &str) -> Option<SelectStatement> {
        match relation {
            "comments" => Some(
                comment::Entity::find()
                    .select_only()
                    .column_as(Expr::col(comment::Column::Id.as_column_ref()).count(), "count")
                    .filter(sea_orm::Condition::any().add(
                        Expr::col(comment::Column::PostId.as_column_ref())
                            .binary(BinOper::Equal, Expr::col(post::Column::Id.as_column_ref())),
                    ))
                    .into_query(),
            ),
            _ => None,
        }
    }

    fn exists_subquery(&self, relation: &str) -> Option<SelectStatement> {
        match relation {
            "comments" => Some(
                comment::Entity::find()
                    .select_only()
                    .column(comment::Column::Id)
                    .filter(/* the same correlation */ sea_orm::Condition::all())
                    .into_query(),
            ),
            _ => None,
        }
    }
}

// Projects comments_count / comments_exists next to the root row.
let select = apply_includes(post::Entity::find(), &plan, &PostRelations)?;
```

The fields of a relation are applied to the statement you load it with:

```rust,ignore
use laravel_rust_query_builder::integrations::sea_orm::{relation_fields, relation_select};

// The relation must be included in the plan.
let fields = relation_fields(&plan, "comments")?;
let statement = relation_select(comment::Entity::find(), fields, &CommentColumns)?;

// `statement` is a `Select`, which SeaORM's `LoaderTrait` accepts as the relation statement.
let comments = posts.load_many(statement, &db).await?;
```

`relation_fields` returns an error when the relation is not included in the plan or when it has
no selected fields: a request that asks for the fields of a relation that is not loaded is
rejected instead of being ignored silently.

### Laravel Rust

Enable the `laravel-rust` feature (and a database driver on your `laravel-rust` dependency) and
map the names to the generated, typed relations of your models.

```rust,ignore
use laravel::db::{Builder, Expr, col};
use laravel::http::Request;
use laravel::model::{HasMany, model};
use laravel_rust_query_builder::integrations::laravel_rust::{
    ColumnMap, RelationMap, apply_filters_and_sorts, apply_includes, apply_pagination,
    resolve_request,
};
use laravel_rust_query_builder::{IncludePath, QueryBuilder};

#[model]
pub struct Post {
    pub id: i64,
    pub status: String,
    #[has_many]
    pub comments: HasMany<Comment>,
}

#[model]
pub struct Comment {
    pub id: i64,
    pub post_id: i64,
}

struct PostColumns;

impl ColumnMap<Post> for PostColumns {
    fn column(&self, name: &str) -> Option<Expr> {
        match name {
            "id" => Some(col("id")),
            "status" => Some(col("status")),
            _ => None,
        }
    }
}

struct PostRelations;

impl RelationMap<Post> for PostRelations {
    fn include(&self, query: Builder<Post>, path: &IncludePath) -> Option<Builder<Post>> {
        match path.segments().join(".").as_str() {
            "comments" => Some(query.with(Post::comments)),
            _ => None,
        }
    }

    fn include_count(&self, query: Builder<Post>, _path: &IncludePath) -> Option<Builder<Post>> {
        Some(query.with_count(Post::comments))
    }

    fn include_exists(&self, query: Builder<Post>, _path: &IncludePath) -> Option<Builder<Post>> {
        Some(query.with_exists(Post::comments))
    }
}

fn resolve_posts(request: &Request) -> Result<Builder<Post>, Box<dyn std::error::Error>> {
    let builder = QueryBuilder::<Builder<Post>>::new()
        .allow_filter("status")
        .allow_sort("id")
        .allow_include("comments")
        .allow_count_include("comments")
        .allow_pagination()
        .default_page_size(20);

    let plan = resolve_request(&builder, request)?;
    let query = apply_filters_and_sorts(Post::query(), &plan, &PostColumns)?;
    let query = apply_pagination(query, &plan);
    Ok(apply_includes(query, &plan, &PostRelations)?)
}
```

As in the SeaORM adapter, `apply_filters_and_sorts` rejects a plan that holds relation
filters: use `apply_filters_and_sorts_with_relations` with the `RelationMap` for those plans.

`fields` are **not** projected onto `Builder<Model>`: Laravel Rust hydrates the complete model
and its builder does not expose `select`, so the projection cannot be applied to it. The
fields stay in the plan (`plan.fields_for_resource("comments")`), but the query does not
select them. Use a `db::table` query with your own `FromRow` type when you need a custom
projection.

## Parity with spatie/laravel-query-builder

The reference is `spatie/laravel-query-builder` 7.3.10 (commit `0593f3d`, 2026-12-03). The
status of every topic is one of:

- **Covered**: the crate offers the same behaviour.
- **Intentional**: the crate behaves differently on purpose, and the reason is in the
  decisions of the project.
- **Gap**: Spatie has it and the crate does not; the issue that follows it tracks the work.

### Filters

| Topic | spatie 7.3.10 | This crate | Status |
| --- | --- | --- | --- |
| Filter registered by name | `partial` | `Exact` | Intentional |
| Filter values | Split by `,`, not trimmed | Split by the configured delimiter, trimmed, empty tokens dropped | Intentional |
| Comparison operator | `AllowedFilter::operator` | `allow_filter_with_operator`; the client never chooses it | Covered |
| Dynamic operator | The client can send the SQL fragment | Not supported | Intentional |
| `beginsWith` / `endsWith` | `AllowedFilter::beginsWith` / `endsWith` | `allow_begins_with_filter` / `allow_ends_with_filter` | Covered |
| Default value | `AllowedFilter::default` | `allow_filter_with_default` | Covered |
| Ignored values | `AllowedFilter::ignore` | `allow_filter_ignoring` | Covered |
| Group of filters | `AllowedFilter::groupOr` / `groupAnd` | `allow_filter_group` with `FilterGroup::or` / `and` | Covered |
| Filter of a relation | `whereHas` over the relation | `allow_relation_filter("posts.title")` and `apply_relation_filters` | Covered |
| `scope` filter | `AllowedFilter::scope` | `allow_scope_filter`, with the handler that builds the condition | Covered |
| `trashed` filter | `AllowedFilter::trashed` | `allow_trashed_filter`, with the soft-delete column of the column map | Covered |
| Alias (`internalName`) | `AllowedFilter::hasMacro` / internal name | `allow_filter_with_alias`, and the plan carries the internal name | Covered |
| `nullable` filter | `AllowedFilter::nullable` | `allow_nullable_filter`, with the strict default of the crate | Covered |
| Required filter | Not available | `allow_required_filter`, with the `MissingRequiredFilter` error | Own extension |

### Sorts

| Topic | spatie 7.3.10 | This crate | Status |
| --- | --- | --- | --- |
| `sort=-created_at` | `-` means descending | Same | Covered |
| `sort=--name` | Accepted as `name` descending | `DisallowedSort` | Intentional |
| Custom sort | `AllowedSort::custom` | `allow_custom_sort` | Covered |
| Default sort | `default_sort` | `default_sort` | Covered |
| Empty `sort=` | Treated as absent | `MalformedQuery` | Intentional |

### Includes

| Topic | spatie 7.3.10 | This crate | Status |
| --- | --- | --- | --- |
| Relation include | `include=posts` | `allow_include` | Covered |
| Nested includes | `posts.comments` also allows `posts` | Exact match | Intentional |
| Count include | `include=postsCount` | `allow_count_include` | Covered |
| Exists include | `include=postsExists` | `allow_exists_include` | Covered |
| `Min`/`Max`/`Sum`/`Avg` includes | `include=postsSum` and friends | `allow_sum_include`, `allow_max_include`, `allow_min_include` and `allow_avg_include` | Covered |
| Custom include | `AllowedInclude::custom` | `allow_custom_include` | Covered |

### Fields

| Topic | spatie 7.3.10 | This crate | Status |
| --- | --- | --- | --- |
| Root fields | `fields=id,name` | `allow_root_fields` | Covered |
| Fields of a relation | `fields[posts]=id,title` | `allow_fields` and the SeaORM `relation_select` | Covered |
| Projection of a relation in Laravel Rust | The framework projects the fields | Not projected: `Builder<Model>` does not expose `select` | Intentional |
| Fields of a relation that is not included | Ignored | Rejected with `MalformedQuery` | Covered |

### Pagination

| Topic | spatie 7.3.10 | This crate | Status |
| --- | --- | --- | --- |
| `page[number]` and `page[size]` | `paginate()` | `allow_pagination`, `default_page_size` | Covered |
| Maximum page size | The application clamps it | `max_page_size` | Covered |
| Values that no engine can represent | The driver fails | Rejected with `InvalidPaginationValue` | Covered |
| Unknown `page[...]` key | Ignored | `MalformedQuery` | Intentional |

### Other differences

| Topic | spatie 7.3.10 | This crate | Status |
| --- | --- | --- | --- |
| Parameter names | Configurable in `config/query-builder.php` | Configurable with `ParseOptions` | Covered |
| Value delimiter | Configurable in `config/query-builder.php` | Configurable with `value_delimiter` | Covered |
| Error messages | HTTP 400 with the rejected and the allowed names | A typed error that names the rejected one and never reveals the allowlist | Intentional |
| Value types | `'true'` and `'false'` are cast to booleans | Strings; the handler validates them | Intentional |
| Permissive mode | `disable_invalid_*_query_exception` | Always strict | Intentional |

## Errors and HTTP status codes

The crate never picks a status code: it returns a typed error and your application maps it. Every
variant names the rejected identifier and never reveals the allowlist.

| Variant | Typical status | Meaning |
| --- | --- | --- |
| `DisallowedFilter`, `DisallowedSort`, `DisallowedInclude`, `DisallowedField`, `DisallowedPagination` | `400 Bad Request` | The client asked for something that is not allowed |
| `MissingRequiredFilter` | `400 Bad Request` | The client did not send a filter the request must contain |
| `MalformedQuery` | `400 Bad Request` | The query string itself is broken |
| `InvalidFilterValue`, `InvalidPaginationValue` | `422 Unprocessable Entity` | The name is allowed but the value is not |
| `UnmappedColumn` | `500 Internal Server Error` | Your `ColumnMap` is missing an entry: a server bug, not client input |

```rust
use laravel_rust_query_builder::QueryBuilderError;

fn status_code(error: &QueryBuilderError) -> u16 {
    match error {
        QueryBuilderError::DisallowedFilter(_)
        | QueryBuilderError::DisallowedSort(_)
        | QueryBuilderError::DisallowedInclude(_)
        | QueryBuilderError::DisallowedField { .. }
        | QueryBuilderError::DisallowedPagination
        | QueryBuilderError::MissingRequiredFilter(_)
        | QueryBuilderError::MalformedQuery(_) => 400,
        QueryBuilderError::InvalidFilterValue { .. }
        | QueryBuilderError::InvalidPaginationValue { .. } => 422,
        QueryBuilderError::UnmappedColumn { .. } => 500,
    }
}
```

## Custom handlers

When a filter needs a value type of your own, implement `FilterHandler`. `validate()` runs
during `resolve()`, before any query object exists; `apply()` then mutates it.

```rust
use laravel_rust_query_builder::{FilterHandler, QueryBuilder, QueryBuilderError, RawQueryParams};

#[derive(Default)]
struct FakeQuery {
    calls: Vec<String>,
}

struct AgeFilter;

impl FilterHandler<FakeQuery> for AgeFilter {
    fn validate(&self, field: &str, values: &[String]) -> Result<(), QueryBuilderError> {
        for value in values {
            value.parse::<i32>().map_err(|_| QueryBuilderError::InvalidFilterValue {
                filter: field.to_owned(),
                value: value.clone(),
                reason: "expected an integer".into(),
            })?;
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

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let raw = RawQueryParams::parse("filter[age]=21")?;

let plan = QueryBuilder::<FakeQuery>::new()
    .allow_custom_filter("age", AgeFilter)
    .resolve(&raw)?; // validate() ran here

let mut ctx = FakeQuery::default();
QueryBuilder::<FakeQuery>::new().apply_custom_handlers(&mut ctx, &plan)?; // apply() ran here
assert_eq!(ctx.calls, ["age=21"]);
# Ok(()) }
```

If a handler implements only `apply()` and fails half-way, the context may be partially mutated:
discard it.

A filter whose condition the application builds **under a name** is a scope filter: see
[Scope filters](#scope-filters).

## Behavior notes

These are the intentional differences against spatie/laravel-query-builder and the edge cases worth
knowing before you wire this into a public API.

- Unknown filters, sorts, includes and fields are rejected with typed errors, never ignored.
- The default filter registration is **exact**, not partial.
- Empty lists are malformed: `sort=`, `include=` and `fields[posts]=` are errors. An empty
  filter value (`filter[status]=`) is an error too, unless the filter was registered with
  `allow_nullable_filter`.
- Malformed bracket syntax is rejected: `filter=status`, `filter[a][b]=x`, `sort[name]=asc`.
- Include paths cannot contain empty segments: `posts..comments`, `.posts` and `posts.` are
  malformed.
- Sort names with more than one `-` prefix (`--name`) are rejected.
- Repeated includes and fields are de-duplicated, keeping the first occurrence in request order.
- Filters are ordered by filter name (a `BTreeMap`), not by the order the client sent them. Sorts
  keep the request order.
- `page[number]` and `page[size]` must be positive integers in bracket notation, and an unknown
  `page[...]` key is malformed whatever its value is.
- Partial, `begins_with` and `ends_with` filters are case insensitive and escape `\`, `%` and
  `_`.
- The comparison operator belongs to the application: `allow_filter_with_operator` registers it and
  the client only sends values.
- A filter registered with a default value is applied when the parameter is absent; a value sent by
  the client wins over the default.
- Ignored values are dropped with a strict comparison, and a filter whose values are all ignored is
  not applied at all.
- Count and exists includes resolve only for relations of the root resource.

## Architecture notes

- **The core stays framework-agnostic.** `RawQueryParams` → `QueryBuilder` →
  `ResolvedQueryPlan` knows nothing about HTTP, SQL or ORMs; `Ctx` is supplied by the
  integration.
- **The mappings are explicit.** `ColumnMap` resolves an allowlisted name to a trusted expression
  or column; `RelationMap` dispatches exact include paths to your typed relations. A missing
  mapping is an error, and a client-supplied name is never used to build an identifier.
- **Pagination is validated in the core and applied by the adapters.** The core builds no SQL.
  SeaORM's `apply_pagination` maps it to `LIMIT`/`OFFSET`; Laravel Rust's `apply_pagination`
  maps it to `Builder::limit`/`offset`.
- **`apply_plan` projects root fields only.** The includes and the per-relation fields are
  validated and carried by the plan, but eager loading and relation projections are
  entity-specific in SeaORM.
- **Count and exists includes are projected, not eager-loaded.** Neither adapter promises a
  specific query count: the N+1 caveat of your own eager-loading strategy still applies.

## Development

```sh
cargo fmt --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-features
cargo test --doc --all-features
```

## License

MIT
