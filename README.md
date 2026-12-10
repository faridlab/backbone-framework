# Backbone Framework

A modular Rust framework for building production-grade backend services. Backbone is organized as a Cargo workspace of focused, independently usable crates — each crate owns a single concern (persistence, auth, queues, search, …) and can be composed to form a complete service.

## Philosophy

- **Lift-and-shift discipline.** Each crate is self-describing: dependencies are declared per-crate, not via `[workspace.dependencies]`. This preserves the property that any crate can be extracted and used on its own.
- **Protocol-agnostic core.** Domain primitives (CQRS, flows, state machines, policies) live in `backbone-core` and are independent of HTTP/gRPC/GraphQL transports.
- **Pluggable backends.** Every infrastructure crate ships multiple implementations behind a trait (e.g. Redis/Memory for cache, S3/MinIO/Local for storage, SMTP/SES/Mailgun for email).
- **Standard 11 endpoints.** Entities built on `backbone-core` automatically expose a consistent CRUD surface across HTTP and gRPC.

## Workspace Crates

| Crate | Purpose |
|---|---|
| [backbone-core](backbone-core/) | Domain primitives: CQRS, flows, state machines, policies, config, module registry, and the 11 standard CRUD endpoints |
| [backbone-orm](backbone-orm/) | Repository pattern, query builder, filtering, migrations, seeding, raw queries |
| [backbone-auth](backbone-auth/) | Authentication: JWT, password hashing, sessions, audit, middleware |
| [backbone-authorization](backbone-authorization/) | Authorization: policies, permission cache, RBAC middleware |
| [backbone-cache](backbone-cache/) | Caching abstraction with Memory and Redis backends |
| [backbone-storage](backbone-storage/) | Object storage with S3, MinIO, and Local backends; compression and security scanning |
| [backbone-email](backbone-email/) | Transactional email with SMTP, SES, and Mailgun providers |
| [backbone-messaging](backbone-messaging/) | Event bus, integration bus, CRUD event envelopes |
| [backbone-queue](backbone-queue/) | Job/message queues with Redis, RabbitMQ, and SQS; FIFO, dedupe, compression, monitoring |
| [backbone-jobs](backbone-jobs/) | Scheduled jobs: cron, pg_cron, in-memory and persistent storage |
| [backbone-search](backbone-search/) | Search abstraction with Elasticsearch and Algolia backends |
| [backbone-graphql](backbone-graphql/) | GraphQL helpers: pagination, error mapping |
| [backbone-rate-limit](backbone-rate-limit/) | Rate limiting with in-memory and Redis storage (dual, with fallback) and HTTP middleware |
| [backbone-health](backbone-health/) | Health checks and readiness/liveness endpoints |
| [backbone-observability](backbone-observability/) | Logging, tracing, metrics, and middleware |
| [backbone-outbox](backbone-outbox/) | Transactional outbox + relay + inbox over Postgres for exactly-once event delivery (no broker) |
| [backbone-maintenance](backbone-maintenance/) | Maintenance-mode gate: rejects requests with `503` + `Retry-After` unless the path is allow-listed |

## Getting Started

Add the crates you need to your service's `Cargo.toml`. Every crate is
published to crates.io, all at the same release version:

```toml
[dependencies]
backbone-core = { version = "2.7.35", features = ["postgres"] }
backbone-orm  = "2.7.35"
backbone-auth = "2.7.35"
```

A requirement like `"2.7.35"` accepts any compatible later release, and
`cargo update` moves your lockfile onto it. The lockfile is where the exact
version is pinned.

To build against an unreleased change, point Cargo at a local checkout
through an untracked `.cargo/config.toml` in your project, leaving
`Cargo.toml` as it is:

```toml
[patch.crates-io]
backbone-core = { path = "../backbone-framework/backbone-core" }
```

Releases up to 2.7.34 were distributed only as git tags
(`{ git = "https://github.com/faridlab/backbone-framework", tag = "v<version>" }`).

Each crate ships with its own `README.md` and `examples/` directory — start there for usage patterns.

## Versioning & Releases

This workspace uses **monorepo versioning**: one version covers every member
crate at a given commit. The authoritative version lives in
`[workspace.metadata.release].version` in [Cargo.toml](Cargo.toml), and every
crate is published under it. Each release is also a git tag `v<version>`
pointing at the commit where that version was set. See
[CHANGELOG.md](CHANGELOG.md) for the release history.

Semver applies to the workspace as a whole:

- **Patch** (`v2.0.0` → `v2.0.1`) — bug fixes; safe to adopt.
- **Minor** (`v2.0.0` → `v2.1.0`) — additive; safe to adopt.
- **Major** (`v2.0.0` → `v3.0.0`) — breaking changes somewhere in the workspace; consumers must opt in.

Releases are cut locally; see [Releasing locally](#releasing-locally).

### Releasing locally

GitHub Actions is off for these repositories, so nothing publishes on merge. A release
runs on a maintainer's machine, from a clean checkout of `main` that equals
`origin/main`, with the crates.io token `cargo login` stored. Each script runs the gate
the retired workflows ran, then publishes only a version crates.io does not have yet,
and only then pushes the `v<version>` tag. `--dry-run` runs the whole gate and stops
before the publish.

```bash
# A module (any crate repository that called crate-release.yml): bump `version`, merge, then
scripts/release-crate.sh ../backbone-tax --dry-run
scripts/release-crate.sh ../backbone-tax

# This workspace: scripts/set-release-version.sh <version>, update CHANGELOG.md, merge, then
scripts/release-framework.sh --dry-run
scripts/release-framework.sh
```

`release-crate.sh` runs build, library tests, the schema rule ratchet (metaphor-schema
pinned, `SCHEMA_PLUGIN_VERSION`), `scripts/module-deps.py`, the package audit,
`scripts/rust-gate.py` (ratchet with a committed `.github/rust-gate.baseline`, report
otherwise) and `cargo publish --dry-run`. `release-framework.sh` runs
`scripts/check-release-version.sh`, the license check and the whole workspace's build
and tests against a throwaway Postgres container (or your `DATABASE_URL`), publishes the
missing crates in dependency order, tags, and creates the GitHub Release. The comments
at the top of each script list every step.

`scripts/rust-gate.py` is the one Rust ratchet for modules and services. By default it
holds the totals a module committed (fmt, clippy, unwrap/expect, deny, schema). Options,
recorded in the baseline once `--write` turns them on, add per-folder rows with generated
files counted apart (`generated:<folder>`), the `#[allow]`-without-reason count, the
inline-test-module count and a guard that fails when any ratchet file (the baseline,
`deny.toml`, `Cargo.toml` lints, `schema/rules.baseline.yaml`) holds more than on
`origin/main`, unless a commit carries a `Baseline-Raise: <file>: <reason>` trailer. The
script's header documents every option; `python3 scripts/test_rust_gate.py` tests it.

A repository outside this one runs the script without copying it: a thin wrapper (for example
reelay-service's `scripts/rust-gate.sh` or the CLI's `scripts/lint-ratchet.sh`) reads a commit and a
sha256 from its `scripts/rust-gate.pin`, downloads `scripts/rust-gate.py` at that commit once into
its git directory, checks the hash on every run and adds its own steps around it.

This workspace holds itself to the same gate: run `scripts/install-hooks.sh` once per clone and
`.githooks/pre-push` runs `scripts/rust-gate.py --changed --guard` before every push;
`release-framework.sh` runs it too and stops the release when it fails.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT), at your option.

## Building

```bash
# Build the entire workspace
cargo build

# Build a single crate
cargo build -p backbone-core

# Run tests for a single crate
cargo test -p backbone-orm

# Run all workspace tests
cargo test
```

## Repository Layout

```
backbone-framework/
├── Cargo.toml              # workspace manifest
├── backbone-core/          # domain primitives + CRUD foundation
├── backbone-orm/           # persistence layer
├── backbone-auth/          # authentication
├── backbone-authorization/ # authorization
├── backbone-cache/         # caching
├── backbone-storage/       # object storage
├── backbone-email/         # transactional email
├── backbone-messaging/     # event/integration bus
├── backbone-queue/         # message queues
├── backbone-jobs/          # scheduled jobs
├── backbone-search/        # search engines
├── backbone-graphql/       # GraphQL helpers
├── backbone-rate-limit/    # rate limiting
├── backbone-health/        # health checks
├── backbone-observability/ # logging, tracing, metrics
├── backbone-outbox/        # transactional outbox + relay + inbox
└── backbone-maintenance/   # maintenance-mode 503 gate
```

## License

See individual crate metadata for license information.
