# laravel-rust-query-builder

A type-safe, idiomatic Rust query builder for Laravel Rust to filter, sort, include relations, and select fields from HTTP query strings—inspired by spatie/laravel-query-builder.

## What it does

- Parses query strings like `filter[status]=active&sort=-created_at&include=posts.comments&fields[posts]=id,title`
- Validates every filter/sort/include/field against explicit allowlists (deny-by-default)
- Produces a typed `ResolvedQueryPlan` that an ORM/framework integration can apply
- Keeps the core framework-agnostic (no HTTP server, no database, no ORM dependency)

## Behavior notes (intentional differences vs spatie)

- Unknown filters/sorts/includes/fields are rejected with typed errors (strict mode only).
- Default filter registration is **exact** (not partial).
- Empty lists are malformed (`sort=`, `filter[status]=`, `include=`, `fields[posts]=`) -> error.
- Malformed bracket syntax is rejected (`filter=status`, `filter[a][b]=x`, `sort[name]=asc`, etc.).
- Includes require exact allowlist matches (allowing `posts.comments` does not implicitly allow `posts`).
- Filter ordering is deterministic by filter key (BTreeMap), not request insertion order.

See `specs/design.md` for the full compatibility table.

## Quick example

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

## Custom handlers

Handlers validate/apply values against your query context type (`Ctx`). The core never executes SQL.

```rust
use laravel_rust_query_builder::{FilterHandler, QueryBuilder, QueryBuilderError, RawQueryParams};

#[derive(Default)]
struct FakeQuery { calls: Vec<String> }

struct AgeFilter;
impl FilterHandler<FakeQuery> for AgeFilter {
    fn apply(&self, _ctx: &mut FakeQuery, field: &str, values: &[String]) -> Result<(), QueryBuilderError> {
        for v in values {
            v.parse::<i32>().map_err(|_| QueryBuilderError::InvalidFilterValue {
                filter: field.to_owned(),
                value: v.clone(),
                reason: "expected an integer".into(),
            })?;
        }
        Ok(())
    }
}

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let raw = RawQueryParams::parse("filter[age]=21")?;
let _plan = QueryBuilder::<FakeQuery>::new()
    .allow_custom_filter("age", AgeFilter)
    .resolve(&raw)?;
# Ok(()) }
```

## Integrations

Adapters live under `integrations/` behind feature flags (core stays ORM/HTTP-free).

### Laravel Rust (request extraction)

Laravel Rust handlers are Axum handlers. Extract query params as key/value pairs in your handler
and pass them to the core (no dependency on `laravel-rust` required):

```rust,ignore
use laravel_rust_query_builder::{QueryBuilder, integrations::laravel::resolve_pairs};

pub async fn index(/* extract query pairs from request */ pairs: Vec<(String, String)>) {
    let builder = QueryBuilder::<()>::new().allow_filter("status").allow_sort("id");
    let plan = resolve_pairs(&builder, pairs).unwrap();
    // apply `plan` through your ORM adapter
}
```

## SeaORM adapter

Enable the `sea-orm` feature to apply validated filters/sorts to a `sea_orm::Select`.

```toml
[dependencies]
laravel-rust-query-builder = { version = "0.1", features = ["sea-orm"] }
```

Map allowlisted names to real columns (keep this explicit; no SQL strings are built):

```rust,ignore
use laravel_rust_query_builder::integrations::sea_orm::{apply_filters_and_sorts, ColumnMap};

struct PostColumns;
impl ColumnMap for PostColumns {
    type Entity = post::Entity;
    fn column(&self, name: &str) -> Option<post::Column> {
        match name {
            "status" => Some(post::Column::Status),
            "created_at" => Some(post::Column::CreatedAt),
            _ => None,
        }
    }
}

let plan = builder.resolve(&raw)?; // builder uses Ctx = sea_orm::Select<post::Entity>
let select = apply_filters_and_sorts(post::Entity::find(), &plan, &PostColumns)?;
// or: apply_plan(...) to also select root fields (fields=id,name)

```

Notes: custom filter handlers can implement `validate()` (runs during `resolve`, before mutating `ctx`); `apply()` then mutates. Handlers that only implement `apply()` keep D-4 risk — discard `ctx/Select` on error.
`apply_plan` also applies root field selection (`fields=id,name`). Includes and per-relation fields are left to the app because SeaORM relations are entity-specific.

## Quick integration shape

```rust,ignore
// 1) parse framework query (string or key/value pairs)
let params = RawQueryParams::from_pairs(request.query_pairs())?;
// 2) resolve against allowlists (deny-by-default)
let plan = builder.resolve(&params)?;
// 3) apply with your adapter/ORM mapping
let query = apply_plan(MyEntity::find(), &plan, &MyColumns)?;
```

## Development

```sh
cargo test
cargo clippy -- -D warnings
cargo fmt --check
```

Real DB check (SeaORM adapter): unit tests (SQL) stay inline; DB execution lives in `tests/sea_orm_db.rs`.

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
