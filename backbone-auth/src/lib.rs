//! Backbone Framework Auth
//!
//! Authentication and authorization system with JWT, password hashing, and RBAC.
//!
//! ## Generic Design
//!
//! This crate provides **generic traits** that modules can implement with their
//! own domain entities. This follows the framework rule: "Backbone is a GENERIC
//! library and must NEVER contain entity-specific code."
//!
//! ### Core Traits
//!
//! - `AuthenticatableUser` - Trait for user entities that can be authenticated
//! - `PermissionLike` - Trait for permission entities
//! - `RoleLike` - Trait for role entities with permissions
//! - `PermissionChecker` - Trait for permission checking services
//! - `UserRepository` - Generic repository trait for user operations
//!
//! ### Default Implementations
//!
//! For testing and simple use cases, default implementations are provided:
//! - `SimpleUser` - Default user struct implementing `AuthenticatableUser`
//! - `SimplePermission` - Default permission struct implementing `PermissionLike`
//! - `SimpleRole` - Default role struct implementing `RoleLike`
//! - `InMemoryPermissionService` - In-memory RBAC service
//!
//! ### Backwards Compatibility
//!
//! Type aliases are provided for backwards compatibility:
//! - `User` = `SimpleUser`
//! - `Permission` = `SimplePermission`
//! - `Role` = `SimpleRole`
//! - `PermissionService` = `InMemoryPermissionService<SimpleRole>`

#[cfg(feature = "axum")]
pub mod audience;
pub mod audit;
pub mod auth_service;
#[cfg(feature = "axum")]
pub mod company;
pub mod grants;
#[cfg(feature = "axum")]
pub mod idempotency;
pub mod jwt;
pub mod middleware;
#[cfg(feature = "axum")]
pub mod org;
pub mod password;
pub mod permissions;
#[cfg(feature = "axum")]
pub mod resolver;
pub mod resource_policy;
pub mod token_generator;
pub mod traits;

// Re-export commonly used types
pub use audit::AuditEvent;
pub use auth_service::*;
pub use jwt::*;
pub use password::*;
// `AuthContext` here is the IDENTITY context (`user_id` / `roles` / `permissions`) — the one
// `ResourcePolicy` and every generated `*_auth.rs` checks against. `traits` has a same-named struct
// carrying request forensics; it is re-exported below as `RequestAuthContext` so `AuthContext`
// resolves to exactly one type at this crate's root.
pub use middleware::{AuthContext, AuthExtractor, AuthMiddleware};
pub use token_generator::TokenGenerator;

/// Permissions as data: canonical names, matching, the grants a person holds and where they are read
/// from (`grants`); the request layer that fills `AuthContext.permissions` from a source (feature
/// `axum`, `resolver`).
pub use grants::{
    GrantError, GrantSource, Grants, LegacySpelling, PermissionRequired, PermissionWaiver,
    GOD_PERMISSION, PERMISSION_REQUIRED,
};
#[cfg(feature = "identity-grants")]
pub use resolver::IdentityGrantSource;
#[cfg(feature = "axum")]
pub use resolver::{resolve_grants, GrantResolver};

/// Tenant binding of session tokens (feature `axum`): the `aud` claim against the request's tenant.
#[cfg(feature = "axum")]
pub use audience::AudienceSource;
/// The HTTP company guard (feature `axum`): derive `company_id` from a signed token, never a request body.
#[cfg(feature = "axum")]
pub use company::{company_auth, CompanyClaims, CompanyContext, CompanyVerifier};
#[cfg(feature = "axum")]
pub use idempotency::{idempotency_middleware, migrate as migrate_idempotency, IdempotencyState};
/// The org-tree session guard and its issuer (feature `axum`, ADR-0028): acting unit +
/// entitlements from a signed token; the issuer mints the pair the guard trusts.
#[cfg(feature = "axum")]
pub use org::{
    org_auth, OrgClaims, OrgContext, OrgIssuer, OrgVerifier, TOKEN_TYPE_ACCESS, TOKEN_TYPE_REFRESH,
};

// ── Backward-compatibility aliases (deprecated) ──
//
// These were `Tenant*` until ADR-0005 established that `company_id` is a legal-entity/books boundary,
// not the tenant (the tenant is the database). The rename is a breaking change for downstream
// consumers pinned to `main` — e.g. serpa-posman-service references `TenantVerifier`. These aliases
// keep such consumers compiling on sync, with a deprecation warning and a migration path. Remove them
// once no consumer references the old names.
#[cfg(feature = "axum")]
#[deprecated(note = "renamed to company_auth (ADR-0005)")]
pub use company::company_auth as tenant_auth;
#[cfg(feature = "axum")]
#[deprecated(note = "renamed to CompanyClaims (ADR-0005)")]
pub use company::CompanyClaims as TenantClaims;
#[cfg(feature = "axum")]
#[deprecated(
    note = "renamed to CompanyContext (ADR-0005: company_id is a legal-entity boundary, not the tenant)"
)]
pub use company::CompanyContext as TenantContext;
#[cfg(feature = "axum")]
#[deprecated(note = "renamed to CompanyVerifier (ADR-0005)")]
pub use company::CompanyVerifier as TenantVerifier;

// Re-export generic traits
pub use permissions::{
    InMemoryPermissionService,
    // Backwards compatibility
    Permission,
    PermissionChecker,
    PermissionLike,
    PermissionService,
    Role,
    RoleLike,
    SimplePermission,
    SimpleRole,
};

pub use traits::{
    AuthRequest,
    AuthResultEnhanced,
    AuthenticatableUser,
    DeviceInfo,
    PasswordPolicy,
    PasswordResetConfirmation,
    PasswordResetRequest,
    // Other types
    RefreshTokenClaims,
    SecurityAlertType,
    SecurityFlags,
    SecurityService,
    SimpleUser,
    TwoFactorChallenge,
    TwoFactorMethod,
    // Backwards compatibility
    User,
    UserRepository,
};

/// Request forensics (IP, user agent, device fingerprint, session) captured at authentication time.
///
/// Renamed on re-export: this used to be exported as `AuthContext`, which collided with the identity
/// context of the same name in `middleware` and silently shadowed it at the crate root — code that
/// wrote `use backbone_auth::AuthContext` and then read `.permissions` did not compile. Reach for
/// `AuthContext` for *who the caller is*, and this for *where the request came from*.
pub use traits::AuthContext as RequestAuthContext;

pub use resource_policy::{
    AccessDenied,
    AuthContextProvider,
    DenyAllResourcePolicy,
    // Simple policy-only guard (used in tests and simple scenarios)
    PermissionGuard,
    PermitAllResourcePolicy,
    ResourceAction,
    ResourcePolicy,
    RoleRequiredPolicy,
    // Generic service-integrated guard (used in generated module code)
    ServicePermissionGuard,
};

/// Auth version
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
