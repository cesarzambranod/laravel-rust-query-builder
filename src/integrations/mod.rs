//! Framework/ORM adapters. Each adapter is behind a feature flag.

/// Dependency-free helpers for Laravel Rust (Axum) request extraction.
pub mod laravel;

#[cfg(feature = "sea-orm")]
pub mod sea_orm;
