# laravel-rust-query-builder

A type-safe, idiomatic Rust query builder inspired by [spatie/laravel-query-builder](https://github.com/spatie/laravel-query-builder).

It parses HTTP query strings, validates them against explicit allowlists (deny-by-default), and produces a typed `ResolvedQueryPlan` that your integration applies. The core is framework/ORM/HTTP/database agnostic.

## Installation

```toml
[dependencies]
laravel-rust-query-builder = "0.6"
```

Optional SeaORM adapter:

```toml
[dependencies]
laravel-rust-query-builder = { version = "0.6", features = ["sea-orm"] }
sea-orm = "1"
```

Optional Laravel Rust adapter:

```toml
[dependencies]
laravel-rust-query-builder = { version = "0.6", features = ["laravel-rust"] }
laravel-rust = { version = "=0.2.0", features = ["database-postgres"] }
```

Enable the database driver your application uses on `laravel-rust` (`database-postgres`,
`database-mysql`, or `database-sqlite`).

## Features

- `sea-orm` (optional): helpers to apply validated filters/sorts/root field selection/pagination to a `sea_orm::Select` (`ColumnMap`, `apply_filters_and_sorts`, `apply_pagination`, `apply_plan`, `apply_includes`, typed filter helpers).
- `laravel-rust` (optional): helpers to resolve Laravel Rust requests and apply filters/sorts, pagination and typed includes to `Builder<Model>` (`resolve_request`, `ColumnMap`, `RelationMap`).

## What it does

- Parses query strings like `filter[status]=active&sort=-created_at&include=posts.comments&fields[posts]=id,title&page[number]=2&page[size]=15`
- Validates every filter/sort/include/field and the pagination bounds against explicit configuration (deny-by-default)
- Produces a typed `ResolvedQueryPlan<Ctx>` for your ORM/framework integration
- Keeps the core free of SQL/HTTP/ORM dependencies

## Behavior notes (intentional differences vs spatie)

- Unknown filters/sorts/includes/fields are rejected with typed errors (strict mode only).
- Default filter registration is **exact** (not partial).
- Empty lists are malformed (`sort=`, `filter[status]=`, `include=`, `fields[posts]=`) -> error.
- Malformed bracket syntax is rejected (`filter=status`, `filter[a][b]=x`, `sort[name]=asc`, etc.).
- Includes require exact allowlist matches (allowing `posts.comments` does not implicitly allow `posts`).
- Include paths cannot contain empty segments (`posts..comments`, `.posts`, `posts.` are malformed).
- Sort names with multiple `-` prefixes (for example `--name`) are rejected.
- Repeated includes and fields are de-duplicated keeping the first occurrence, in request order.
- Filter ordering is deterministic by filter key (`BTreeMap`), not request insertion order.
- Pagination is denied by default: `page[...]` is rejected until `allow_pagination()` (or a page-size configuration) is set.
- `page[number]` defaults to `1`; `page[size]` uses `default_page_size` when omitted, and a page number without a size or default is rejected.
- `page[size]` above `max_page_size` is rejected. Pagination keys must use bracket notation and positive integers (`page=1`, `page[foo]=1`, `page[a][b]=1`, `page[number]=0` and `page[size]=` are rejected).
- An unknown `page[...]` key is malformed whatever its value is (`page[foo]=1` and `page[foo]=abc` are both `MalformedQuery`).
- When both `default_page_size` and `max_page_size` are set, the effective default is the smaller of the two, so a server-side default above the cap cannot break every request; a client-supplied `page[size]` above the cap is still rejected.
- A page number or page size whose resulting `LIMIT`/`OFFSET` does not fit in a signed 64-bit integer is rejected with `InvalidPaginationValue`, so no adapter can be handed a value the database cannot represent.
- Partial filters are **case insensitive** and escape the `LIKE` metacharacters (\`, `%` and `_`), like spatie/laravel-query-builder. The SeaORM adapter emits `LOWER(column) LIKE LOWER(?) ESCAPE '\\'`; the Laravel Rust adapter uses its own escaped and case insensitive `contains`.
- `begins_with` and `ends_with` filters are anchored patterns (`LIKE 'value%'` and `LIKE '%value'`), not the partial `LIKE '%value%'`. They are case insensitive and escaped in both adapters.
- Comparison operators (`=`, `<>`, `<`, `<=`, `>`, `>=`) are registered by the application with `allow_filter_with_operator`. The client never chooses the operator. `!=` with several values is a `NOT IN` in SeaORM and a `NOT (IN (...))` in Laravel Rust, the predicate its query builder exposes.
- A filter registered with a default value is applied when the parameter is absent from the request; a value sent by the client wins over the default.
- Ignored values are dropped with a strict comparison, and when every value of the filter is ignored the filter is not applied at all.
- Count and exists includes are requested as `include=postsCount` and `include=postsExists`. They resolve only when the count/exists include was allowed for that relation, and only for relations of the root resource.

## Example 1: core (parse -> allowlist -> plan)

`RawQueryParams::parse` accepts a raw query string (with or without a leading `?`).

```rust
use laravel_rust_query_builder::{QueryBuilder, RawQueryParams};

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let raw = RawQueryParams::parse(
    "filter[status]=active&sort=-created_at&include=posts.comments&fields[posts]=id,title&page[number]=2&page[size]=10",
)?;

let plan = QueryBuilder::<()>::new()
    .allow_filter("status")              // exact
    .allow_sort("created_at")
    .allow_include("posts.comments")
    .allow_fields("posts", ["id", "title"])
    .default_sort("id")
    .allow_pagination()
    .default_page_size(20)
    .max_page_size(50)
    .resolve(&raw)?;

assert_eq!(plan.filters[0].field, "status");
assert_eq!(plan.sorts[0].field, "created_at");
assert_eq!(plan.includes[0].segments(), &["posts".to_string(), "comments".to_string()]);
let pagination = plan.pagination.unwrap();
assert_eq!((pagination.page, pagination.per_page), (2, 10));
assert_eq!(pagination.offset(), 10);
# Ok(()) }
```

## Example 2: HTTP / framework-agnostic request extraction (Axum / Laravel Rust handlers)

Laravel Rust handlers are Axum handlers. Extract query params as key/value pairs in your handler
and pass them to the core (no dependency on `laravel-rust` required):

```rust
use laravel_rust_query_builder::{QueryBuilder, RawQueryParams, SortDirection};

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let pairs = vec![
    ("filter[status]".to_string(), "active".to_string()),
    ("sort".to_string(), "-id".to_string()),
];

let params = RawQueryParams::from_pairs(pairs)?;
let plan = QueryBuilder::<()>::new()
    .allow_filter("status")
    .allow_sort("id")
    .resolve(&params)?;

assert_eq!(plan.filters[0].field, "status");
assert_eq!(plan.sorts[0].field, "id");
assert!(matches!(plan.sorts[0].direction, SortDirection::Desc));
# Ok(()) }
```

Or use the helper:

```rust
use laravel_rust_query_builder::{integrations::laravel::resolve_pairs, QueryBuilder};

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let builder = QueryBuilder::<()>::new().allow_filter("status").allow_sort("id");
let plan = resolve_pairs(&builder, vec![("filter[status]", "active"), ("sort", "-id")])?;
assert_eq!(plan.sorts[0].field, "id");
# Ok(()) }
```

For handlers that already expose a plain pair slice, use the dependency-free HTTP integration:

```rust
use laravel_rust_query_builder::{integrations::http::resolve_pairs, QueryBuilder};

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let builder = QueryBuilder::<()>::new().allow_filter("status").allow_sort("id");
let pairs = vec![
    ("filter[status]".to_string(), "active".to_string()),
    ("sort".to_string(), "-id".to_string()),
];
let plan = resolve_pairs(&builder, &pairs)?;
assert_eq!(plan.filters[0].field, "status");
# Ok(()) }
```

## Example 3: SeaORM adapter

Enable feature `sea-orm`. Map allowlisted names to real columns (explicit; no SQL strings built).

```rust,ignore
use laravel_rust_query_builder::integrations::sea_orm::{
    apply_filters_and_sorts, apply_pagination, apply_plan, apply_typed_exact_filter_mut, ColumnMap,
};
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

let plan = builder.resolve(&raw)?; // builder uses Ctx = sea_orm::Select<post::Entity>
let select = apply_filters_and_sorts(post::Entity::find(), &plan, &PostColumns)?;
// apply_plan also applies page[number]/page[size] as LIMIT/OFFSET,
// or apply root field selection too (fields=id,name):
let select = apply_plan(post::Entity::find(), &plan, &PostColumns)?;
// Use apply_pagination(select, &plan) when you only need the limits.
```

Typed custom-filter helper (validates/parses all values before mutating the select):

```rust,ignore
use laravel_rust_query_builder::integrations::sea_orm::apply_typed_exact_filter_mut;

// inside a FilterHandler<sea_orm::Select<post::Entity>>::apply(...)
apply_typed_exact_filter_mut(&mut select, post::Column::Id, "id", values, |v| {
    v.parse::<i32>().map_err(|e| e.to_string())
})?;
```

## Example 4: Laravel Rust model adapter

Enable the `laravel-rust` feature and a database driver on the application's Laravel Rust
dependency. Map query names to trusted expressions and dispatch include paths to generated,
typed relations:

```rust
#[cfg(feature = "laravel-rust")]
mod laravel_rust_example {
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
            match path.segments() {
                [relation] if relation == "comments" => Some(query.with(Post::comments)),
                _ => None,
            }
        }
    }

    fn resolve_posts(request: &Request) -> Result<Builder<Post>, Box<dyn std::error::Error>> {
        let builder = QueryBuilder::<Builder<Post>>::new()
            .allow_filter("status")
            .allow_sort("id")
            .allow_include("comments")
            .allow_pagination()
            .default_page_size(20);
        let plan = resolve_request(&builder, request)?;
        let query = apply_filters_and_sorts(Post::query(), &plan, &PostColumns)?;
        let query = apply_pagination(query, &plan);
        Ok(apply_includes(query, &plan, &PostRelations)?)
    }
}
```

`fields` remain available in the resolved plan but are not projected onto `Builder<Model>`, which
hydrates the complete model. Use a `db::table` query and an application `FromRow` type for custom
projections.

## Example 5: pagination defaults, caps and bounds

`default_page_size` is the server-side fallback and `max_page_size` is the cap for
client-supplied sizes. The fallback is capped by the same limit, so the two can never contradict
each other.

```rust
use laravel_rust_query_builder::{QueryBuilder, QueryBuilderError};

# fn main() -> Result<(), Box<dyn std::error::Error>> {
// The effective default is min(default_page_size, max_page_size) = 50.
let plan = QueryBuilder::<()>::new()
    .default_page_size(100)
    .max_page_size(50)
    .resolve_str("page[number]=2")?;
let pagination = plan.pagination.unwrap();
assert_eq!(pagination.per_page, 50);
assert_eq!(pagination.offset(), 50);

// A client-supplied size above the cap is still rejected.
assert!(matches!(
    QueryBuilder::<()>::new()
        .allow_pagination()
        .max_page_size(50)
        .resolve_str("page[size]=51"),
    Err(QueryBuilderError::InvalidPaginationValue { parameter, .. }) if parameter == "page[size]"
));

// A page number whose offset no database could represent is rejected, never applied.
assert!(matches!(
    QueryBuilder::<()>::new()
        .allow_pagination()
        .resolve_str("page[number]=9223372036854775807&page[size]=2"),
    Err(QueryBuilderError::InvalidPaginationValue { parameter, .. }) if parameter == "page[number]"
));
# Ok(()) }
```

## Example 6: comparison operators, default and ignored values, count includes

```rust
use laravel_rust_query_builder::{FilterOperator, IncludeKind, QueryBuilder};

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let plan = QueryBuilder::<()>::new()
    .allow_filter_with_operator("salary", FilterOperator::GreaterThanOrEqual)
    .allow_filter_with_default("status", "active")
    .allow_filter_ignoring("kind", ["all"])
    .allow_count_include("posts")
    .resolve_str("filter[salary]=300&filter[kind]=all,post&include=postsCount")?;

// The filters are ordered by name, not by request order.
assert_eq!(plan.filters[0].field, "kind");
assert_eq!(plan.filters[0].values, ["post"]); // "all" is ignored
assert_eq!(plan.filters[1].operator(), Some(FilterOperator::GreaterThanOrEqual));
assert_eq!(plan.filters[2].field, "status");
assert_eq!(plan.filters[2].values, ["active"]); // the default value

assert_eq!(plan.includes[0].segments(), ["posts"]);
assert_eq!(plan.includes[0].kind(), IncludeKind::Count);
# Ok(()) }
```

The SeaORM adapter projects the count and the exists subqueries next to the root row, with the
Laravel aliases (`comments_count`, `comments_exists`):

```rust,ignore
use laravel_rust_query_builder::integrations::sea_orm::{RelationMap, apply_includes};
use sea_orm::sea_query::{BinOper, Expr, SelectStatement};

struct Relations;

impl RelationMap for Relations {
    fn count_subquery(&self, relation: &str) -> Option<SelectStatement> {
        match relation {
            "comments" => Some(
                comments::Entity::find()
                    .select_only()
                    .column_as(Expr::col(comments::Column::Id.as_column_ref()).count(), "count")
                    .filter(sea_orm::Condition::any().add(
                        Expr::col(comments::Column::PostId.as_column_ref())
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
                comments::Entity::find()
                    .select_only()
                    .column(comments::Column::Id)
                    .filter(/* the same correlation */ sea_orm::Condition::all())
                    .into_query(),
            ),
            _ => None,
        }
    }
}

let select = apply_includes(post::Entity::find(), &plan, &Relations)?;
`

The Laravel Rust adapter maps them to the generated `with_count`/`with_exists`:

```rust,ignore
impl RelationMap<Post> for PostRelations {
    fn include(&self, query: Builder<Post>, path: &IncludePath) -> Option<Builder<Post>> {
        match path.segments() {
            [relation] if relation == "comments" => Some(query.with(Post::comments)),
            _ => None,
        }
    }

    fn include_count(&self, query: Builder<Post>, path: &IncludePath) -> Option<Builder<Post>> {
        Some(query.with_count(Post::comments))
    }

    fn include_exists(&self, query: Builder<Post>, path: &IncludePath) -> Option<Builder<Post>> {
        Some(query.with_exists(Post::comments))
    }
}
```

## Custom handlers

Handlers validate/apply values against your query context type (`Ctx`). The core never executes SQL.

```rust
use laravel_rust_query_builder::{FilterHandler, QueryBuilder, QueryBuilderError, RawQueryParams};

#[derive(Default)]
struct FakeQuery { calls: Vec<String> }

struct AgeFilter;
impl FilterHandler<FakeQuery> for AgeFilter {
    fn validate(&self, field: &str, values: &[String]) -> Result<(), QueryBuilderError> {
        for v in values {
            v.parse::<i32>().map_err(|_| QueryBuilderError::InvalidFilterValue {
                filter: field.to_owned(),
                value: v.clone(),
                reason: "expected an integer".into(),
            })?;
        }
        Ok(())
    }
    fn apply(&self, ctx: &mut FakeQuery, field: &str, values: &[String]) -> Result<(), QueryBuilderError> {
        ctx.calls.push(format!("{field}={}", values.join(",")));
        Ok(())
    }
}

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let raw = RawQueryParams::parse("filter[age]=21")?;
let plan = QueryBuilder::<FakeQuery>::new()
    .allow_custom_filter("age", AgeFilter)
    .resolve(&raw)?; // validate() runs here
let mut ctx = FakeQuery::default();
QueryBuilder::<FakeQuery>::new().apply_custom_handlers(&mut ctx, &plan)?; // apply() runs here
# Ok(()) }
```

## Scope & Architecture Notes

- **The core stays framework-agnostic.** `RawQueryParams` → `QueryBuilder` → `ResolvedQueryPlan` knows nothing about HTTP, SQL or ORMs; `Ctx` is supplied by the integration. The `laravel-rust` feature adds an optional adapter without changing the dependency-free `integrations::laravel` key/value helpers. The adapter is pinned to Laravel Rust 0.2.0; applications enable the database driver they use.
- **Laravel Rust mappings are explicit.** `resolve_request` parses the raw request URI with the core parser. `ColumnMap<Model>` must map each filter/sort name to a trusted expression; `RelationMap<Model>` dispatches exact include paths to generated typed relations. A missing mapping is an error, and user-supplied names are never interpolated into SQL identifiers.
- **Pagination is validated in the core and applied by adapters.** `page[number]` and `page[size]` are parsed and bounded before a plan exists; `ResolvedPagination` exposes `page`, `per_page` and `offset()`. The core builds no SQL. SeaORM's `apply_pagination` (and `apply_plan`) map it to `LIMIT`/`OFFSET`; Laravel Rust's `apply_pagination` maps it to `Builder::limit`/`offset`.
- **Pagination values are bounded to what a database can represent.** The core rejects a page size or offset above `i64::MAX` (`MAX_PAGINATION_VALUE`) with `InvalidPaginationValue`, and the adapters clamp `LIMIT`/`OFFSET` to the same bound. A hand-built plan can therefore never make a driver panic.
- **`apply_plan` projects root fields only.** `plan.includes` and `plan.fields[relation]` are validated and carried by the plan, but relation loading and per-relation projection are entity-specific in SeaORM. `include_column` maps the first include segment to an explicitly mapped root column; it does not load relations or guarantee a query count. `apply_plan` applies filters, sorts and the root projection (`fields=id,name`); the application/entity layer handles includes and relation fields with its eager-loading strategy.
- **Count and exists includes are projected, not eager-loaded.** A count/exists include is a correlated subquery, not a relation: the SeaORM `apply_includes` projects it as `comments_count`/`comments_exists` and the Laravel Rust `RelationMap::include_count`/`include_exists` map it to `with_count`/`with_exists`. The application owns the subquery (it knows the related entity, the foreign key and the correlated column); the crate only projects it with the right alias. Neither adapter promises a specific query count: the N+1 caveat of the application eager-loading strategy still applies.
- **Custom handlers follow `validate()` + `apply()`.** `resolve()` runs every custom handler's `validate()` before a plan exists, so no `Ctx` is touched until the whole query is known to be valid; `apply()` only mutates. A handler that implements only `apply()` and fails mid-way may leave `Ctx` partially mutated: discard it. For typed SeaORM filters, `apply_typed_exact_filter` / `apply_typed_exact_filter_mut` parse every value before mutating the `Select`.
- **Errors carry context; the application picks the status.** Every `QueryBuilderError` variant exposes the rejected identifier (field, path or value) and a reason, and none reveals the allowlist. A typical mapping is `Disallowed*` (including `DisallowedPagination`) and `MalformedQuery` → `400 Bad Request`, `InvalidFilterValue` and `InvalidPaginationValue` → `422 Unprocessable Entity`, and `UnmappedColumn` → `500 Internal Server Error`. `DisallowedField` includes the root or named resource (`fields[posts]`). SeaORM and Laravel Rust report a missing `ColumnMap` entry as `UnmappedColumn`; treat it as a server configuration bug, not client input. Laravel Rust relation mappings that are absent from a `RelationMap` remain `MalformedQuery`.

### Error handling

```rust,ignore
use laravel_rust_query_builder::QueryBuilderError;

match error {
    QueryBuilderError::DisallowedField { field, resource } => {
        // 400: `resource` is None for `fields=...` and Some(name) for `fields[name]=...`.
    }
    QueryBuilderError::UnmappedColumn { column, operation } => {
        // 500: the server's ColumnMap is missing `column` for `operation`.
    }
    QueryBuilderError::DisallowedPagination => {
        // 400: pagination is not enabled on the QueryBuilder.
    }
    QueryBuilderError::InvalidPaginationValue { parameter, value, reason } => {
        // 400/422: `parameter` is page[number] or page[size]; `value` and `reason` explain why.
    }
    _ => {}
}
```

## Development

```sh
cargo fmt --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-features
cargo test --doc --all-features
```

Real DB check (SeaORM adapter): SQL-building unit tests stay inline; DB execution lives in `tests/sea_orm_db.rs`. The Laravel Rust adapter tests use SQLite only as a development driver; application dependencies must enable their own driver.

```sh
# SQLite (no services needed)
cargo test --features sea-orm

# Postgres (docker compose)
docker compose -f docker/compose.yml up -d
DATABASE_URL='postgres://query:query@127.0.0.1:54329/query_builder' cargo test --features sea-orm
docker compose -f docker/compose.yml down -v
```

## License

MIT
