# Changelog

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
