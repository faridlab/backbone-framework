//! Backbone Framework Authorization
//!
//! Centralized RBAC authorization service with cross-module support.

#![warn(missing_docs)]
#![warn(clippy::all)]

pub mod cache;
pub mod middleware;
pub mod service;
pub mod traits;
pub mod types;

/// Redis-backed permission cache (requires `redis` feature)
#[cfg(feature = "redis")]
pub mod redis_cache;

// Re-exports for convenience
pub use cache::{CacheError, InMemoryPermissionCache, PermissionCacheBackend};
pub use middleware::*;
pub use service::*;
pub use traits::*;
pub use types::*;
