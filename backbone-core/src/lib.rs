//! Backbone Framework Core
//!
//! Foundation for generic CRUD system with 11 standard endpoints.
//! This is the core package that can be published and reused across projects.
//!
//! # Key Components
//!
//! - **`CrudService` trait**: Core async trait for entity CRUD operations
//! - **`BackboneCrudHandler`**: Generic Axum router builder for all 11 endpoints
//! - **`extractors::JsonOrForm`**: Body extractor that accepts JSON or
//!   url-encoded form payloads; `BackboneCrudHandler` uses it so every generated
//!   endpoint accepts both content types.
//! - **Response types**: `ApiResponse`, `PaginatedResponse`, `BulkResponse`
//! - **Utilities**: Timestamp, ID generation, pagination, validation
//! - **Persistence**: Generic repositories for PostgreSQL and in-memory storage
//!
//! # Quick Start
//!
//! ## Option 1: Using BackboneCrudHandler (recommended)
//!
//! ```ignore
//! use backbone_core::{CrudService, BackboneCrudHandler, ApiResponse};
//!
//! // 1. Implement CrudService for your entity
//! impl CrudService<User, CreateUserDto, UpdateUserDto> for UserCrudService {
//!     // ... implement all 11 methods
//! }
//!
//! // 2. Create router with all 11 endpoints
//! let routes = BackboneCrudHandler::<_, User, CreateUserDto, UpdateUserDto, UserResponse>
//!     ::routes(Arc::new(user_crud), "/api/v1/users");
//! ```
//!
//! ## Option 2: Using Generic Repositories
//!
//! ```ignore
//! use backbone_core::persistence::{InMemoryRepository, PostgresRepository, CrudRepository};
//!
//! // For testing/prototyping
//! let repo = InMemoryRepository::<User>::new();
//!
//! // For production (requires "postgres" feature)
//! let repo = PostgresRepository::<User>::new(pool);
//! ```

// Macros must be declared before any items that use them.
// `#[macro_export]` makes them available as `backbone_core::impl_crud_repository!`.
pub mod macros;
pub use macros::log_include_hydration_failure;

/// Number of standard CRUD endpoints generated per entity
pub const STANDARD_ENDPOINT_COUNT: usize = 12;

pub mod builder;
pub mod client_ip;
pub mod config;
pub mod crud;
pub mod entity;
pub mod extractors;
pub mod grpc;
pub mod http;
pub mod notifier_port;
pub mod permission;
pub mod persistence;
pub mod registry;
pub mod repository;
pub mod request_pool;
pub mod serde_helpers;
pub mod specification;
pub mod utils;

// Module system - Laravel-style service provider pattern
pub mod module;
pub mod module_registry;

// DDD Pattern modules
pub mod aggregate;
pub mod command;
pub mod domain_service;
pub mod error;
pub mod query;
pub mod value_object;

// Generic base layer — Phase 0 composition foundation
pub mod actor_roles;
pub mod bulk;
pub mod cqrs;
pub mod graphql;
pub mod integration;
pub mod notification;
pub mod policy;
pub mod row_rule;
pub mod service;
pub mod usecase;
pub mod validation;
pub mod violation;
pub mod write_guard;
pub mod write_hooks;

// Category C generic base traits — Phase 0 extension for trigger/flow/projection
pub mod flow;
pub mod projection;
pub mod state_machine;
pub mod trigger;
pub mod workflow;

/// OpenAPI/Swagger schema generation (feature `openapi`).
#[cfg(feature = "openapi")]
pub mod openapi;

#[allow(deprecated)]
pub use trigger::{
    ActionExecutor, TriggerContext, TriggerContextMut, TriggerEvent, TriggerHandler,
    TriggerRegistry,
};

// Re-export core types for convenience
pub use builder::*;
pub use entity::*;
pub use grpc::*;
pub use repository::*;

// Configuration exports
pub use config::{
    // App config
    AppConfig,
    BackboneConfig,
    BucketConfig,
    CacheConfig,
    ConfigChangeEvent,
    ConfigError,
    ConfigLoader,
    ConfigResult,
    ConfigValue,
    // Configuration Bus for cross-module config sharing
    ConfigurationBus,
    // Context config
    ContextsConfig,
    CsrfConfig,
    // Database config
    DatabaseConfig,
    Environment,
    // Features config
    FeaturesConfig,
    // Logging config
    LoggingConfig,
    LoggingFileConfig,
    // Module configs
    ModulesConfig,
    // Monitoring config
    MonitoringConfig,
    PasswordHasherConfig,
    PostmanConfig,
    RateLimitingConfig,
    RedisEventBusConfig,
    SapiensAuthConfig,
    SapiensConfig,
    SapiensLockoutConfig,
    // Security config
    SecurityConfig,
    SecurityHeadersConfig,
    // Server config
    ServerConfig,
    SmtpConfig,
    StorageConfig,
    TemplatesConfig,
};

// HTTP module exports - primary API for generic CRUD
pub use http::{
    // Field-level security scope (injected by the app's auth middleware)
    AccessScope,
    // Response types
    ApiResponse,
    BackboneCrudHandler,
    BackboneHttpHandler,
    BatchIdsRequest,
    BulkCreateRequest,
    BulkPatchItem,
    BulkPatchRequest,
    BulkResponse,
    BulkUpdateItem,
    // Core generic CRUD components
    CrudService,
    FilterOptions,
    // Request types
    ListQueryParams,
    ListRequest,
    PaginatedApiResponse,
    PaginatedResponse,
    // Legacy
    PaginationRequest,
    PaginationResponse,
    SortOrder,
    UpsertRequest,
};

// OpenAPI component template (feature `openapi`)
#[cfg(feature = "openapi")]
pub use openapi::BackboneComponents;

// Utility exports
pub use utils::{
    days_ago, days_from_now, hours_ago, hours_from_now, is_valid_email, is_valid_username,
    is_valid_uuid, minutes_from_now, new_id, new_id_string, normalize_string, now, parse_id,
    BackboneError, PaginationMeta as BackbonePaginationMeta, PaginationParams,
};

// Persistence layer exports - Generic repositories
pub use persistence::{
    AdapterError,
    // Core traits
    CrudRepository,
    // Adapters for bridging Repository to CrudService
    CrudServiceAdapter,
    // In-memory repository (always available)
    InMemoryRepository,
    PartialUpdatable,
    PersistentEntity,
    Reference,
    RepositoryError,
    SearchableRepository,
    SimpleCrudServiceAdapter,
    Versioned,
};

// Specification pattern exports - DDD business rules
pub use specification::{
    // Helper function
    predicate,
    AlwaysFalse,
    // Common specifications
    AlwaysTrue,
    // Composite specifications
    AndSpecification,
    NotSpecification,
    OrSpecification,
    PredicateSpecification,
    // Core trait
    Specification,
    SpecificationEvaluator,
    // Result and evaluator
    SpecificationResult,
};

// PostgreSQL exports (requires "postgres" feature)
#[cfg(feature = "postgres")]
pub use persistence::{PostgresEntity, PostgresRepository, PostgresRepositoryBuilder};

// Service Registry exports - Module service discovery
pub use registry::{
    HealthStatus,
    // Core trait
    ModuleService,
    RegistryHealth,
    RegistryStatistics,
    // Metadata
    ServiceDescriptor,
    // Health types
    ServiceHealth,
    // Registry
    ServiceRegistry,
};

// Module System exports - Laravel-style service provider pattern
pub use module::{BackboneModule, MigrationInfo, SeedInfo};

pub use module_registry::{ModuleRegistry, ModuleRegistryError, ModuleRegistryResult};

// DDD Pattern exports - Domain-Driven Design traits
pub use domain_service::{DomainService, TransactionalDomainService};

pub use command::{
    Command, CommandDispatcher, CommandHandler, ValidatableCommand, ValidatingCommandHandler,
};

pub use query::{
    CacheableQuery, PaginatedQuery, PaginatedQueryResult, Query, QueryDispatcher, QueryHandler,
};

pub use value_object::{OptionalValueObject, ValueObject, ValueObjectError};

pub use aggregate::{AggregateMetadata, AggregateRoot, EventSourcedAggregate, InvariantAggregate};

pub use error::{CommonError, ErrorCategory, ErrorResponse, ModuleError};

// Generic base layer re-exports
pub use violation::{code_from_constraint, Violation};
pub use write_guard::{AllowAll, GuardOutcome, WriteCtx, WriteGuard, WriteKind};
// The hooks' own context is `write_hooks::WriteCtx`: not re-exported here, where `WriteCtx` is
// already the write guard's.
pub use service::{
    ApplyUpdateDto, FromCreateDto, GenericCrudService, NoOpLifecycle, ServiceError,
    ServiceLifecycle, ServiceResult,
};
pub use write_hooks::{Change, ChangeKind, DeclaredEvent, NoWriteHooks, WriteHooks};

pub use usecase::{
    CreateUseCase, DefaultHooks, DeleteUseCase, EntityFactory, EntityUpdater, GetUseCase,
    ListParams, ListResult, ListService, ListUseCase, UpdateUseCase, UseCaseError, UseCaseHooks,
    UseCaseResult, UseCaseService,
};

pub use validation::{
    EntityValidator, FieldRule, MaxLength, NonNegative, OptionalNotBlank, Regex, RequiredString,
    RequiredUuid, ValidationError, ValidationErrors,
};

pub use policy::{
    AllOfPolicy, AnyOfPolicy, DenyAllPolicy, DomainPolicy, NotPolicy, PermitAllPolicy,
    PolicyContext, PolicyDecision, PolicyOutcome,
};

pub use bulk::{
    BulkCapableService, BulkFailureMode, BulkItemResult, BulkOperationConfig,
    BulkOperationProgress, BulkOperationResult, GenericBulkService,
};

pub use integration::{
    identity_adapter, EventBridge, IdentityAdapter, IntegrationError, ModuleAdapter,
    ProjectionAdapter,
};

pub use cqrs::{
    CqrsReadService,
    // Service contracts
    CqrsService,
    // Handlers
    GenericCommandHandler,
    // Commands
    GenericCreateCommand,
    GenericDeleteCommand,
    // Queries
    GenericGetQuery,
    GenericListDeletedQuery,
    GenericListQuery,
    GenericQueryHandler,
    GenericRestoreCommand,
    GenericUpdateCommand,
};

pub use graphql::{
    GenericGraphQLResolver, GraphQLCapableService, GraphQLListResult, GraphQLPaginationInput,
};

// grpc module already fully re-exported via `pub use grpc::*` above.
// GenericGrpcService, GrpcCapableService and all gRPC types are available at crate root.

/// Core version
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The 11 standard Backbone endpoints that are auto-generated for each entity:
/// 1. GET /api/v1/{collection} - List (paginated, filtered, sorted)
/// 2. POST /api/v1/{collection} - Create
/// 3. GET /api/v1/{collection}/:id - Get by ID
/// 4. PUT /api/v1/{collection}/:id - Full update
/// 5. PATCH /api/v1/{collection}/:id - Partial update
/// 6. DELETE /api/v1/{collection}/:id - Soft delete
/// 7. POST /api/v1/{collection}/bulk - Bulk create
/// 8. POST /api/v1/{collection}/upsert - Upsert
/// 9. GET /api/v1/{collection}/trash - List deleted
/// 10. POST /api/v1/{collection}/:id/restore - Restore
/// 11. DELETE /api/v1/{collection}/empty - Empty trash
pub const STANDARD_ENDPOINTS: [&str; 11] = [
    "GET /api/v1/{collection}",
    "POST /api/v1/{collection}",
    "GET /api/v1/{collection}/:id",
    "PUT /api/v1/{collection}/:id",
    "PATCH /api/v1/{collection}/:id",
    "DELETE /api/v1/{collection}/:id",
    "POST /api/v1/{collection}/bulk",
    "POST /api/v1/{collection}/upsert",
    "GET /api/v1/{collection}/trash",
    "POST /api/v1/{collection}/:id/restore",
    "DELETE /api/v1/{collection}/empty",
];
