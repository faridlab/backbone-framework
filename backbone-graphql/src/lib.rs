//! GraphQL runtime support for the Backbone Framework
//!
//! Provides common types, pagination, and error handling
//! for generated GraphQL resolvers.

pub mod error;
pub mod pagination;

pub use error::*;
pub use pagination::*;

// Re-export async-graphql for convenience
pub use async_graphql;
