# laravel-rust-query-builder

A type-safe, idiomatic Rust query builder inspired by [spatie/laravel-query-builder](https://github.com/spatie/laravel-query-builder).

It parses HTTP query strings, validates them against explicit allowlists (deny-by-default), and produces a typed `ResolvedQueryPlan` that your integration applies. The core is framework/ORM/HTTP/database agnostic.

## Installation

```toml
[dependencies]
laravel-rust-query-builder = "0.1"
```

Optional SeaORM adapter:

```toml
[dependencies]
laravel-rust-query-builder = { version = "0.1", features = ["sea-orm"] }
sea-orm = "1"
```

## Features

- `sea-orm` (optional): helpers to apply validated filters/sorts/root field selection to a `sea_orm::Select` (`ColumnMap`, `apply_filters_and_sorts`, `apply_plan`, typed filter helpers).

## What it does

- Parses query strings like `filter[status]=active&sort=-created_at&include=posts.comments&fields[posts]=id,title`
- Validates every filter/sort/include/field against explicit allowlists (deny-by-default)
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
- Filter ordering is deterministic by filter key (`BTreeMap`), not request insertion order.

See `specs/design.md` for the full compatibility table.

## Example 1: core (parse -> allowlist -> plan)

`RawQueryParams::parse` accepts a raw query string (with or without a leading `?`).

```rust
use laravel_rust_query_builder::{QueryBuilder, RawQueryParams};

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let raw = RawQueryParams::parse(
    "filter[status]=active&sort=-created_at&include=posts.comments&fields[posts]=id,title",
)?;

let plan = QueryBuilder::<()>::new()
    .allow_filter("status")              // exact
    .allow_sort("created_at")
    .allow_include("posts.comments")
    .allow_fields("posts", ["id", "title"])
    .default_sort("id")
    .resolve(&raw)?;

assert_eq!(plan.filters[0].field, "status");
assert_eq!(plan.sorts[0].field, "created_at");
assert_eq!(plan.includes[0].segments(), &["posts".to_string(), "comments".to_string()]);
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
    apply_filters_and_sorts, apply_plan, apply_typed_exact_filter_mut, ColumnMap,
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
// or apply root field selection too (fields=id,name):
let select = apply_plan(post::Entity::find(), &plan, &PostColumns)?;
```

Typed custom-filter helper (validates/parses all values before mutating the select):

```rust,ignore
use laravel_rust_query_builder::integrations::sea_orm::apply_typed_exact_filter_mut;

// inside a FilterHandler<sea_orm::Select<post::Entity>>::apply(...)
apply_typed_exact_filter_mut(&mut select, post::Column::Id, "id", values, |v| {
    v.parse::<i32>().map_err(|e| e.to_string())
})?;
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

- **The core is decoupled from `laravel-rust` 0.2.0 (beta).** `RawQueryParams` → `QueryBuilder` → `ResolvedQueryPlan` knows nothing about HTTP, SQL or ORMs; `Ctx` is supplied by the integration. `laravel-rust` 0.2.0 still moves its query/model API (`laravel::db` / `laravel::model`), so there is deliberately no native adapter: handlers extract key/value pairs (`RawQueryParams::from_pairs`, `integrations::http::resolve_pairs`, `integrations::laravel::resolve_pairs`) and the plan is applied to SeaORM or to the application's own query type. A native adapter can be added behind an optional feature once that API is stable.
- **`apply_plan` projects root fields only.** `plan.includes` and `plan.fields[relation]` are validated and carried by the plan, but relation loading and per-relation projection are entity-specific in SeaORM. `include_column` maps the first include segment to an explicitly mapped root column; it does not load relations or guarantee a query count. `apply_plan` applies filters, sorts and the root projection (`fields=id,name`); the application/entity layer handles includes and relation fields with its eager-loading strategy.
- **Custom handlers follow `validate()` + `apply()`.** `resolve()` runs every custom handler's `validate()` before a plan exists, so no `Ctx` is touched until the whole query is known to be valid; `apply()` only mutates. A handler that implements only `apply()` and fails mid-way may leave `Ctx` partially mutated: discard it. For typed SeaORM filters, `apply_typed_exact_filter` / `apply_typed_exact_filter_mut` parse every value before mutating the `Select`.
- **Errors carry context; the application picks the status.** Every `QueryBuilderError` variant exposes the rejected identifier (field, path or value) and a reason, and none reveals the allowlist. A typical mapping is `Disallowed*` and `MalformedQuery` → `400 Bad Request`, `InvalidFilterValue` → `422 Unprocessable Entity`. One case to watch: the SeaORM adapter reports a missing `ColumnMap` entry as `MalformedQuery`, which is a server configuration gap rather than a client error.

## Development

```sh
cargo fmt --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-features
cargo test --doc --all-features
```

Real DB check (SeaORM adapter): SQL-building unit tests stay inline; DB execution lives in `tests/sea_orm_db.rs`.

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
