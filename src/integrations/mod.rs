//! Framework/ORM adapters. Each adapter is behind a feature flag.

/// Dependency-free HTTP query-pair helpers.
pub mod http;
/// Dependency-free helpers for Laravel Rust (Axum) request extraction.
pub mod laravel;

/// Optional integration with Laravel Rust's typed model query builder.
#[cfg(feature = "laravel-rust")]
pub mod laravel_rust;

#[cfg(feature = "sea-orm")]
pub mod sea_orm;
