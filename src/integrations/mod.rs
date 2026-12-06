//! Framework/ORM adapters. Each adapter is behind a feature flag.

#[cfg(feature = "sea-orm")]
pub mod sea_orm;
