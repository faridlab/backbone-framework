//! Backbone Framework Rate Limiting Module
//!
//! Provides rate limiting middleware for Axum with pluggable storage backends.
//!
//! # Storage Backends
//!
//! - **InMemoryStorage** (default) — Per-instance rate limiting
//! - **RedisStorage** (feature `redis`) — Distributed rate limiting across instances

pub mod dual;
mod limiter;
mod middleware;
mod proxy;
mod storage;
mod types;

#[cfg(feature = "redis")]
mod redis_storage;

pub use limiter::RateLimiter;
pub use middleware::{
    from_config, new as middleware, rate_limit_middleware, FailMode, KeyExtractor,
    RateLimitMiddleware,
};
pub use proxy::{InvalidProxy, TrustedProxies};
pub use storage::{InMemoryStorage, StorageBackend};
pub use types::{
    IncrementOutcome, RateLimitConfig, RateLimitError, RateLimitResponse, RateLimitResult,
    RateLimitState,
};

#[cfg(feature = "redis")]
pub use redis_storage::RedisStorage;
