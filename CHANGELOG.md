# Changelog

All notable changes to this workspace are documented here. Format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versions adhere to
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

The version below is the **monorepo version** — the same number applies to
every member crate at this commit. From 2.7.35 every crate is published to
crates.io under that version, and downstream projects depend on it by semver
requirement (`backbone-core = "2.7"`). Releases up to 2.7.34 were distributed
only as git tags (`{ git = "...", tag = "v<version>" }`).

The release workflow reads the section matching the git tag's version and
uses it as the GitHub Release body. If no matching section is found it falls
back to the `## [Unreleased]` section.

## [Unreleased]

## [3.25.0] - 2027-01-01

### Security

- **`backbone-email`: at debug level the log held the mail account's password and every mail in full.**
  The SMTP library was built with its own logging on, which writes the whole conversation with the server:
  the sign-in (user name and password in base64), the addresses, and the text with any code or link in it.
  That logging is now off. This crate's own debug lines named the sender, the recipients, the subject, the
  SMTP user name and the server's words; they now say only whether the mail was taken and with which code. A
  host that ran with debug logging on for every crate should treat those logs as holding the password. A
  host that turns on lettre's `tracing` feature itself gets that logging back.

- **`backbone-email`: the `Debug` text of its types held people and secrets.** `SmtpConfig` showed the
  password and the user name; `EmailMessage`, `EmailAddress`, `EmailAttachment` and `TemplateRenderResult`
  showed addresses, names, subjects and content; `EmailError` and `EmailDeliveryReport` showed the server's
  words, which often repeat the recipient's address. They no longer do. The text of an `EmailError` is as
  before, server's words included, because hosts read the reply code out of it.
- **`backbone-email`: `SmtpConfig` is serialized without its password**, also by `to_json`. It could never be
  read back, so nothing in this workspace relied on it; a host that must store the password takes it from the
  field.
- **`backbone-email`: a mail to something that is no address is refused without repeating it.** The text was
  "Invalid recipient email address: …" and is now "Invalid recipient email address".

### Fixed

- **`backbone-email`: `SmtpConfig::timeout` was stored and never used.** Every network step waited up to 60
  seconds. It now takes the configured seconds, 30 by default; `0` keeps 60.
- **`backbone-email`: a send had no limit as a whole**, so a server that answers drop by drop held it for
  ever. It now ends after 60 seconds, or twice the timeout when that is longer;
  `SmtpEmailService::with_send_limit` sets another limit. A send that ran out of time may still arrive: the
  server can have taken the mail without saying so in time. `test_connection` has the same limit.
- **`backbone-email`: a send blocked the thread it ran on**, and with it every other task there. It now
  waits on a thread of its own, at most 32 per service. A send therefore needs a Tokio runtime with its
  timer on, and a timeout a host puts around it now works.
- **`backbone-email`: the outcome of every mail was kept in memory for ever.** A service now remembers the
  last 10,000; `get_delivery_status` answers `None` for older ones.

- **`backbone-email`: `SmtpConfig::hello_name` was stored and never used.** The server is now greeted with it;
  without one, or with an empty one, with this machine's host name as before. A name with a space or a line
  break fails `validate`.
- **Two tests reached real services by default.** `backbone-email`'s `smtp_test` connected to a public mail
  provider, and `backbone-queue`'s trait test called Amazon SQS with the credentials of the machine. The first
  now needs `SMTP_TEST_CATCHER`, which must be an address of this machine, and the second `SQS_QUEUE_URL`;
  without them they say that they were skipped.

### Added

- **`backbone-email`: `SmtpEmailService::send_detailed`** sends like `send` and describes a failure in
  fields: `SmtpSendError` has the server's reply `code` (550), its `enhanced_code` (5.1.1), and a `failure`
  that says whether the mail may still arrive. Its text leaves the server's words out, because they often
  repeat the recipient's address, so it is safe to log. `send` returns the same errors with the same text as
  before, and `SmtpSendError` turns into that `EmailError`.

## [3.24.0] - 2026-12-31

### Fixed

- **`backbone-orm`: a request dropped inside a write transaction could lend its scope to the next one.**
  The scope was cleared inside the open transaction, and the rollback that followed brought it back.
  The transaction now always ends first. A request dropped while its scope was being cleared kept part
  of it; the clearing now starts over. When clearing fails, the connection is closed in every case.
- **`backbone-orm::write_tx`: a write could answer `Ok` with nothing, or only part of it, saved.** It
  happened when a write nested in it was dropped alone (a timeout around it) or refused by the database
  and the error was ignored. A dropped nested write is now undone alone and the outer write is saved,
  without being handed an error the dropped statement answers later. Where that is not possible, the
  outer write is rolled back and answers an error. That includes a step cut while its own inner write is
  beginning or ending, and a statement of the outer write, reads included, that ran while a nested one
  was open and was undone with it. One case stays open: a request's statement run outside any write,
  beside an open write of the same request, is lost silently when that write is undone.
- **`backbone-orm::write_tx`: a request that went on after its write was dropped while it began lost
  what it wrote next.** It is saved now.
- **`backbone-orm::write_tx`: a write that had failed before its end answered only that the transaction
  "is aborted".** It now says that a statement in it failed and that its error was ignored or came late.

### Added

- **`backbone-orm::release_check::close_unclean`**: a check a host puts on its pool options. It closes a
  returned connection that still has a transaction open or a request's settings on it. It covers what
  this crate cannot: a plain `pool.begin()` dropped while it begins leaves its transaction open in
  `sqlx` before 0.9.1, and the next write on that connection is lost. Off by default: it costs a round
  trip each time a connection returns, and takes the pool's `after_release` hook. A setting name
  Postgres would not know is refused when the options are made.

### Changed

- **`backbone-orm::write_tx`: write transactions opened side by side on one connection take turns.**
  Two in a `join!`, nested in one write or opened by one request, used to mix their savepoints, so one
  that failed could undo the other's work. Each now waits until the one before it has ended. A write that
  has started must therefore be polled to its end, or dropped, before another opens beside it: not left
  in a `select!` by reference, in a stream or `FuturesUnordered` no longer read, or in a struct, and not
  waiting for the other through a channel. A write logs a warning after 5 seconds of waiting and is
  refused with an error after 30. That also meets code that runs one write after the other, when the
  earlier one was dropped while its statement still waits on the server, for a row lock say: set a
  `lock_timeout` below 30 seconds.
- **`backbone-outbox::supervise`: a failed relay restarts after at most five seconds, not a minute.**
  Everything staged during a database outage waited up to a minute after the database was back. A
  long outage now logs about twelve error lines a minute per schema instead of one.

## [3.23.0] - 2026-12-24

### Fixed

- **`backbone-orm::write_tx`: a write dropped while it began or committed left its transaction open.**
  A server drops a request when its client hangs up. The connection then went back to the pool still
  inside the transaction, so a later request could wait on its locks or have its own write rolled
  back. The transaction is now rolled back, or its connection closed.
- **`backbone-auth::idempotency` now applies a keyed write once in the cases it missed.**
  - A token that names no company (such as the ones `backbone-sapiens` issues) was passed through
    without protection; its keys are now remembered per user.
  - A retry that arrived while the first request still ran was a second write. The key is now
    claimed before the handler runs, and such a retry gets `503` with `Retry-After`.
  - A successful answer over 64 KiB reached the client empty. It now arrives and is replayed whole.
  - When the key cannot be claimed (database error, or `migrate_idempotency` did not run) the answer
    is `503`; the write ran unprotected before.

  Upgrading: `migrate_idempotency` updates the existing table, so keep calling it at startup.

### Added

- **Shared helpers that composed modules each carried a private copy of.** Additive only, no
  signature changes:
  - `backbone-core::request_pool` (`current`, `bind_request_pool`, `with_pool_scope`): the
    tenant-routed request pool made visible to services through a task-local.
  - `backbone-core::client_ip::caller_ip`: the caller's address, trusting `X-Forwarded-For` only
    behind a trusted proxy.
  - `backbone-core::serde_helpers::double_option`: tells an absent field from an explicit `null`.
  - `backbone-core::notifier_port::PortDelivery`: the `Sent` / `Unwired` outcome shared by
    host-installed notification ports.
  - `backbone-orm::org_scope::{relay_ambient_scope, legacy_company_echo}` and
    `backbone-orm::db_fault::is_unique_violation`.

### Changed

- `scripts/rust-gate.py` is now the one clippy ratchet for the framework's other Rust repositories
  too: reelay-service and the metaphor CLI and plugins run it through thin wrappers that fetch it by a
  pinned commit. To count those repositories exactly as their own scripts did, its per-folder rows
  now cover every target (binaries and examples, not only the library), leave fixture indexing and
  arithmetic in test code alone (as they already did unwrap and expect), treat `tests.rs` and
  `*_test_support.rs` files as test code, and make the totals they break down the sums of the rows.
  A nested Cargo workspace is skipped. New flags: `--skip-deny` (for a wrapper that runs cargo deny
  itself) and `--list-files`; `--report` prints the rows; the cargo command can be a wrapper (`CARGO`).
  A baseline without the per-folder option counts exactly as before.

## [3.22.0] - 2026-12-09

### Changed

- **Framework library code no longer panics on a poisoned lock or an absent value.** The in-memory
  repository, the maintenance gate and the log buffer recover a poisoned lock instead of panicking on
  every later call. The SMTP message build, the next cron run and the company-binding rollback return
  their crate's error instead of unwrapping, and response building, option handling and slug checks no
  longer unwrap. Constant regexes, metric definitions and the Argon2 parameters keep their `expect`
  under a documented `#[allow]`. No public signature changes.
- **Every crate forbids unsafe code** (`#![forbid(unsafe_code)]`), so an unsafe block cannot be added
  without a deliberate lint change. No crate used unsafe code.
- The whole workspace is formatted with rustfmt, so `cargo fmt --check` passes.

### Added

- `scripts/rust-gate.py`, the shared Rust ratchet for modules and services, can count findings per
  folder, keep generated files apart, check that every `#[allow]` gives a reason, count inline test
  modules and refuse a change that raises a ratchet file against `origin/main`. Every option is off by
  default, so existing baselines keep their meaning. A committed baseline for the framework crates
  starts the ratchet here.

### Fixed

- The workflow engine's live test compiles only with the `postgres` feature, and the Rust gate's
  clippy counts are the same on every run.

## [3.21.0] - 2026-12-08

### Changed

- **`backbone-core` / `backbone-orm`: a database that cannot answer is a 503, not a 500.** A new
  `RepositoryError::Unavailable` variant (a breaking change for a `match` on `RepositoryError` with no
  wildcard arm) carries the failures where a retry may succeed: a lost or refused connection, a TLS
  failure, a pool that timed out or closed, a crashed driver worker, SQLSTATE class `08` and `57P01`,
  `57P02`, `57P03`, `53300`. `RepositoryError::from_source` finds them through any `anyhow` context
  (and in `OrgScopeError::Database`) by the driver's error type, never by the message. The generic
  HTTP layer and `service_error_response` answer it 503 with `UNAVAILABLE_MESSAGE`; any other server
  fault stays a 500 with `INTERNAL_ERROR_MESSAGE`, and neither body carries the cause, which is
  logged. The classifier is public as `backbone_orm::db_fault` (`is_unavailable`,
  `is_unavailable_cause`, `is_unavailable_state`) for handlers that answer a database failure
  themselves.

## [3.20.1] - 2026-12-06

### Fixed

- **`backbone-email`: a send to an SMTP server that is down is now an `Err`.** `SmtpEmailService::send`
  used to return `Ok` with a report whose status was `Failed` when the server refused the connection or
  the message, so a caller that only checked `Ok` versus `Err` (for example `.send(m).await.map(|_| ())`)
  took the failure for a delivered mail. It now returns `Err(EmailError::SmtpSend)` unless the server
  accepted the message; the failure is still recorded in the delivery status and the stats, and
  `send_template` still returns one report per recipient. A caller that matched on `Ok(report)` with
  `report.status == Failed` must match the `Err` instead. The connection pool was not at fault: lettre
  already drops a dead pooled connection before reuse.

### Added

- **Typed request-scope handles** in `backbone-orm` (`scoped_conn`), additive: the existing scope
  helpers are unchanged. `ScopedPool` replaces `PgPool` in a module service and has no path to the
  bare pool except the explicit `unfenced_pool()`; `ScopedConn` is the scope's own connection, minted
  only by the scope entry points and lent to the body, so it cannot be forged, cloned or moved into a
  spawned task. `enter_org_scope` joins an identical ambient scope and refuses a different one with
  `ScopeError::NestedScope` instead of nesting; a tenant's pool refuses another tenant's scope
  (`OtherDatabase`). The rules are pinned by `compile_fail` doctests and live tests.

## [3.20.0] - 2026-12-05

### Added

- **`backbone-testing`**, a test harness for modules. A test needs only `DATABASE_URL`: the harness
  builds a template database once from the module's migrations (sibling modules' migrations listed
  first), reused across runs while the files are unchanged, and gives every test its own clone of it.
  Tests are isolated, run in parallel and pass the same way on rerun, with no hand-prepared database.
  Also: `TestDatabase::begin` for a transaction rolled back on drop, and `in_company_scope` to run test
  code inside the single-company org scope a composing service binds per request.

## [3.19.0] - 2026-10-20

### Added

- **Field-level permissions** (ADR-0033, second amendment). An entity may declare fields a caller may see
  and set only while holding a permission: the generated `EntityRepoMeta::field_permissions()` returns
  `(field, permission)` pairs (empty default), and the generic routes enforce the gate from the caller's
  resolved grants — the same source the route layer reads (`*:*` and the wildcards hold everything, a
  caller with no `AuthContext` holds nothing):
  - the value is **redacted to `null`** (the key stays, so response shapes are stable and a client cannot
    tell a redaction from a stored null) on the record, the list, the trash, the write's own response and
    the audited-history answers;
  - the row an `?include=` expands is redacted too, by the **target's own** gate — the gate is registered
    under the target's table (`backbone_orm::field_permission_registry`, mirroring the secret registry), so
    a cross-module include (a salary through a timeoff list) is covered even though the including module
    knows the target only as a table name;
  - a filter, sort, search column or aggregate naming the field is refused `400 invalid_query` with the new
    stable reason **`field_permission`** on the parameter that named it, for a non-holder (a holder may
    ask);
  - a create, PUT, PATCH or their bulk forms naming the field — either casing, `null` included, presence
    is the setting — is refused `422` with code **`field_permission_required`** and `params.permission`,
    for a caller who holds the route's permission but not the field's.
  Hand-written routes gain `without_secrets_for(&ctx, response)`; `without_secrets` keeps its shape and now
  redacts every gated field (fail-closed).

### Changed

- **Breaking for a module that adopts a gated field:** a list request naming the field is refused for
  callers who hold the route's read but not the field's permission (such a request was answered), and
  those callers' responses change from the value to `null` on every read surface. Adoption is per schema;
  a module that declares no gate is unchanged.

## [3.18.0] - 2026-10-19

### Fixed

- **Every paged read has a deterministic total order.** A list with no sort had no `ORDER BY`, so Postgres
  returned rows in physical order, which changes after an update or a vacuum: offset paging over such a list
  could repeat a row on one page and skip another between two fetches (the first row of an unsorted
  `GET /users?limit=3` changed between two captures with no deploy in between). One rule now covers the list,
  the filtered list, the search, the trash and the keyset walk: the order is the request's sorts followed by
  the primary key `id` ascending, unless `id` is already one of the sorts; with no sort it is `id` ascending.
  The order rides the primary-key index when nothing else is sorted, so `LIMIT` still reads only the page.
  Rows that tie on the sort key were already ordered by `id`; the unsorted list was the gap. The helpers that
  never took a sort follow the same key: `GenericCrudRepository::list_paginated` (both delete modes) now
  orders by `id` ascending, and `list_deleted` by `deleted_at` descending then `id`. An aggregate's groups
  order by count descending then group key, so the `group_limit` cut no longer varies between runs.
  `backbone-core`'s `PostgresRepository` list, search and `find_by_field` queries end `created_at DESC` on
  the key column, and `InMemoryRepository` pages in key order instead of hash order.

- **A keyset walk over a list sorted by an enum or a timestamp column lost its cursor.** The boundary row's
  value was decoded as `text`, which the driver refuses for an enum (and for a `timestamp` without a time
  zone), so a page that said more rows followed (`has_more`) handed out no `next_cursor`: the walk ended
  after its first page, with no error. The label is now read as text without the type check, and a
  `timestamp` as a timestamp. Found by the order probes of the conformance suite.

### Changed

- **Behaviour change: the default order of an unsorted list is now `id` ascending.** It used to be
  undefined (in practice insertion order on a table never updated, physical order after), and
  `GenericCrudRepository::list_paginated` returned `id` descending. A consumer that relied on either to show
  newest first or oldest first must say so with a sort (`sort=-created_at`, `sort=created_at`); the webapp
  passes its own default sort. `id` is a random uuid on most tables, so the new default is stable, not
  chronological.
- An unsorted list that has more rows now hands out `meta.next_cursor` / `prev_cursor` like a sorted one,
  because its order is the key and a cursor cut in it can be continued. It reads the same rows as before; no
  catalog round trip is added to it.

## [3.17.0] - 2026-10-18

### Added

- **backbone-orm** — `QueryParamError` and `QueryParamReason`: one refused query parameter, as the parameter
  the client sent, a stable reason code (`unknown_column`, `unknown_operator`, `invalid_field_name`,
  `invalid_value`, `not_a_number`, `invalid_cursor`, `too_deep`, `unknown_relation`, `not_numeric`,
  `unsupported_operator`) and a sentence that never carries SQL or an internal name. `parse_filters` and the
  repository raise it (a bad operator, field name or paging number; a cursor nobody issued; an aggregate
  column the table lacks); `attribute_query_error` names the parameter behind a database refusal (a
  missing column, a value the column cannot take, an operator its type lacks) by matching it to the raw
  query map, and `attribute_operator_error` narrows the operator case with the table's column types.
- **backbone-core** — `http::ListQuery`, the extractor of every list-shaped route, which refuses a `page` or
  `limit` that is not a number by name; `violation::INVALID_QUERY` and `Violation::invalid_query`.
- **backbone-core** — `notification`: the delivery of `NotificationRequested` rows (ADR-0034, amendment).
  `NotificationDelivery` is what a notification module implements (`deliver` answers `Delivered`, `Retry` or
  `Reject`); `NotificationDispatcher` is the outbox relay's sink (`dispatcher.sink()`), which claims each
  request with `inbox::once` in a transaction held across the delivery, maps `Retry` to a pending row and
  `Reject`, a malformed payload and the retry limit (`RetryPolicy`, counted in the dispatcher, in memory) to a
  dead one with the reason, and preserves the record's correlation and causation ids;
  `RecordingDelivery` is the test double. No mail module ships with it.

### Changed

- **List requests refuse a bad parameter by name.** A list, the trash, a count or an aggregate that carries a
  parameter the request got wrong answers `400` with one violation per parameter, coded `invalid_query`, its
  `path` the parameter as sent and its `params` `{parameter, reason}`, and a sentence that names both. This
  replaces `Invalid query parameter or filter` with no path, and the database's own sentence on a count or an
  aggregate. **Behaviour change for a client that relied on being ignored**: an unknown filter operator
  (`priority[neq]`, which was dropped, so the list answered more rows than asked for), a filter or sort key
  that is not a field name, a non-numeric `offset` / `pageSize` / `perPage`, a `sort_order` other than
  `asc` / `desc`, an `include` or `with` that names no relation of the entity, and a `fields` entry that is
  not a field name are now refused. A well-formed `fields` entry the response lacks is still ignored. A
  `page` or `limit` that is not a number answers the JSON envelope instead of axum's plain-text 400, and a
  page past the offset ceiling or a request that names a secret field answers `invalid_query` on the
  parameter instead of `invalid_request` on no path. `service_error_status` answers `400` for a violation set
  that is all `invalid_query`, and `RepositoryError::from_source` turns a `QueryParamError` into it.
- **backbone-orm** — an aggregate's refusals (`group_by`, `sum`, `avg`, `min`, `max`, `group_label`) are
  `QueryParamError`s naming that parameter. `AggregateFieldError` stays as a type, but the repository no longer
  returns it: code that downcast to it must downcast to `QueryParamError`.

### Breaking

No public struct gained a field and no trait a method without a default; `QueryParamReason` and
`PendingNotification` are `#[non_exhaustive]`. What can still break a caller is behaviour:

- `backbone_orm::parse_filters` (and so every `list_with_filters*` and `aggregate_with_filters`) returns `Err`
  where it used to skip: an unknown operator, a key that is not a field name (a bracket key already
  returned a plain error), a sort or `searchFields` column that is not a field name, a non-numeric
  `offset` / `page` / `limit` / `pageSize`. A non-HTTP caller that fed it free-form keys and relied on the
  skipping must filter them first. The error is a `QueryParamError`.
- A client that sent an unknown operator, `include`, `sort_order` or the like and got a list anyway now
  gets a `400` (see Changed); the webapp's documented "unknown operator = silent no-op" no longer holds.
- The code of the too-deep-page and secret-field refusals is `invalid_query` on the parameter, not
  `invalid_request` on no path; a client matching the old code must match the new one.
- `AggregateFieldError` is no longer returned by an aggregate (see Changed).

### Fixed

- **backbone-orm** — `bulk_soft_delete`, `bulk_restore`, `bulk_permanent_delete`, `bulk_delete` and the
  full-row `bulk_update` took a pooled connection with only the company bound when no write transaction was
  open, so under an org-unit fence they saw no row, matched none of their ids and refused the whole batch.
  They now begin on the request's own connection, as `bulk_create` does (inside `in_write_tx` they were
  already a savepoint of it, and still are). Without a request scope nothing changes.


## [3.16.0] - 2026-10-18

### Added

- **backbone-core** — `workflow`: the engine of the schema's `schema/workflows` with `config.executor: engine`
  ([ADR-0035](../../docs/handbook/adr/0035-workflow-engine.md)). `WorkflowEngine` keeps an instance and a step
  log per workflow in `<schema>.bb_workflow_instances` and `bb_workflow_steps` (fenced by company, one
  `UNIQUE (workflow, trigger_event_id)` so a replayed start event starts nothing): `on_event` starts the
  workflows an outbox record triggers and resumes the instances waiting for it (a resume is claimed with
  `inbox::once` in its own transaction and matched by a stored `(wait_event, wait_key)` under the event's
  company); each step runs in **one** `in_write_tx` that commits the step's writes, its log row and the
  instance update together; a transient failure retries with a stored backoff (three attempts by default,
  `config.retry` or a step's `retry:` otherwise), a business failure (`NotFound`, `Validation`,
  `Violations`, `AlreadyExists`) is routed to `on_failure.next` or fails the instance, and a failed instance
  compensates the steps whose condition holds, last first, each in its own transaction and once;
  `sweep` (`workflow_timer_sweep`, every minute, `FOR UPDATE SKIP LOCKED`) takes a wait's `on_timeout`,
  expires an instance past its deadline, runs a failed step again when its backoff has passed, and drives
  on an instance a crash left `running`; `persistence: false` runs a flow end to end in one transaction.
  `BackgroundTasks` (the module's `background_tasks()`) is what a composing service wires: `deliver` as the
  relay's sink and `timer_sweep` as the job. The engine stages `emit_event` and a terminal's `emit` as outbox
  rows and `send_email`, `notify`, `send_notification` and `send_sms` as `NotificationRequested`, all in the
  step's transaction with the instance's correlation id and the starting event as cause. The module is
  `workflow::{expr, spec, schema, engine}`: the closed expression set (`Expr`, `Template`, `Tpl`, `eval`,
  `Funcs`), the compiled `WorkflowSpec` and the `WorkflowDefinition` trait a generated module implements,
  the tables as SQL (`schema::migration_sql`), and the engine (feature `postgres`).
- **backbone-core** — the sqlx dependency of `backbone-core` enables its `json` feature (the engine reads and
  writes `jsonb`).

- **backbone-core** — the workflow engine acts under the org unit of the event that started an instance
  (ADR-0029). A step runs from a delivered event or the sweep, with no request to bind a scope; the engine
  now binds one itself (`with_org_request_scope` over the new `OrgScope::for_unit_of_company`), so an outbox
  fenced by org unit (`backbone-outbox`'s `multi_tenant`) admits every row it stages (`emit_event`,
  notifications, a terminal's `emit`, compensation). Without it those writes were refused by the fence and the
  instance ended `running` (fixed before the first release). The instance and its step rows carry a nullable
  `org_unit_id`; `workflow::schema::org_fence_sql` fences both tables by unit; `Tenant` (company and unit)
  is what `run`, `compensate`, `cancel` and `describe` take (a bare company converts); the sweep runs each
  instance under its own company and unit.
- **backbone-outbox** — `OutboxRecord::org_unit_id` (and `with_org_unit_id`): the org unit the event was
  staged under, which the relay reads back from the table. Constructing the struct with a literal needs the
  new field; `OutboxRecord::new` is unchanged.
- **backbone-orm** — `OrgScope::for_unit_of_company(unit, company)`: a scope that acts at one unit for a
  company's legacy fence, for work done on behalf of an event.

### Deprecated

- **backbone-core** — the `flow` module (`FlowError`, `FlowStatus`, `FlowInstance`, `FlowExecutor`,
  `WorkflowContext`, `WorkflowStep`): an in-memory instance with no persistence, wait, timer or compensation
  that nothing used. Declared workflows run through `backbone_core::workflow`. It is removed after one minor
  release.

### Breaking changes

- **backbone-outbox** — `OutboxRecord` gained the public field `org_unit_id`. Code that builds an `OutboxRecord`
  with a struct literal outside the crate must add `org_unit_id: None` (the value `OutboxRecord::new` sets);
  construction through `OutboxRecord::new` is unaffected. This was released in 3.16.0 under the heading
  "None" by mistake; no released module builds the struct by literal, and serpa-service needed the one-line
  addition at seven call sites.

## [3.15.0] - 2026-10-18

### Added

- **backbone-core** — runtime support for generated hook triggers, in `write_hooks`: `in_trigger(f)`
  counts how deeply trigger runs nest in a task-local and refuses the run past `TRIGGER_MAX_DEPTH` (8)
  with the violation `TRIGGER_DEPTH_EXCEEDED` (`trigger_depth_exceeded`), so a cycle of triggers that
  write through each other's services ends in a coded 422 that rolls the write back
  (`current_trigger_depth()` reads the level); `NotificationRequested`, the outbox row a trigger's
  `send_email` or `notify` stages (channel, template, rendered body, recipients, variables, the trigger
  that asked) with `record(aggregate, id, company, ctx)` carrying the write's correlation and causation
  ids; `ScheduledTrigger`, a scheduled trigger entry's name, schedule and description;
  `Change::after_mut()` and `Change::before_and_after_mut()`, the row about to be stored for a hook that
  fills a field. `row_rule::to_json` and `to_text` turn a rule value into JSON (a whole number is an
  integer, a time its RFC 3339 text) or message text.
- **backbone-core** — `CrudPermissions::public(gate)` and `is_public(gate)`: the routes of a public gate
  carry no permission layer and read no `AuthContext`, so reference data a schema declares `public:` is
  served to an unauthenticated caller where the host mounted the routes outside its authentication
  layer; every other gate is guarded as before, and an upsert needs the half of it that is not public.

### Deprecated

- **backbone-core** — the `trigger` module (`TriggerHandler`, `TriggerEvent`, `TriggerContext`,
  `TriggerContextMut`, `ActionExecutor`, `TriggerRegistry`). Nothing called the registry and the executor
  only logged; hook triggers now run through `write_hooks` (the generated `<Model>WriteHooks` and
  `<Model>Triggers`). It is removed after one minor release.

### Breaking changes

None.

## [3.14.0] - 2026-10-18

### Added

- **backbone-orm** — `in_write_tx(pool, work)`: one task-local database transaction around everything
  a write does, committed when `work` returns `Ok`, rolled back when it returns `Err` or is dropped.
  It begins on the request scope's dedicated connection when there is one (the fence variables and
  audit attribution set at session level hold inside it), else on a pool connection with the task's
  company or org scope and audit actor bound transaction-locally. While one is active every scoped
  statement helper and repository write runs on it and does not commit, bulk paths use savepoints,
  and a write transaction opened inside another is a savepoint of it. `current_write_tx()`,
  `in_write_tx_scope()`, `in_write_tx_result` (which keeps `WriteTxFailure::{Inner, Db}` apart) and
  `WriteTx::conn()` expose it. With no write transaction active every path behaves exactly as before.
  Postgres' quiet rollback on `COMMIT` of an aborted transaction is turned into an error, and a
  dropped future rolls the transaction back and closes the connection if that fails.
- **backbone-core** — `write_hooks`: `WriteHooks<E>` (defaulted async `before` and `after`),
  `Change` (`Created`, `Updated`, `Transitioned` with the verb and the states it left and entered,
  `Deleted`, `Restored`), `WriteCtx` (correlation id, causation id, actor, company, outbox schema,
  `stage`), `DeclaredEvent` and `payload_from_row` for the generated event payloads, and
  `GenericCrudService::with_write_hooks`. Every generic write (create, update, patch, put, delete,
  restore, hard delete, their bulk forms, `empty_trash`, `restore_all` and a transition) now runs in
  one `in_write_tx` in the order guard, `ServiceLifecycle::before_*`, `WriteHooks::before`,
  repository write, `ServiceLifecycle::after_*`, `WriteHooks::after`, commit, so a failing hook or an
  event that cannot be staged rolls back the row. The in-process `CrudEventPublisher` fires after the
  commit. `CrudRepository::write_pool` (defaulted to none; `impl_crud_repository!` implements it)
  names the pool the transaction opens on; a repository without one runs the write as before.
  `http::correlation_middleware` binds the request's `x-correlation-id` for the writes of the generic
  write routes (a composing service's audit attribution wins when it binds one). Not breaking: the
  `WriteCtx` of the write guard keeps its name and path, the hooks' context is
  `write_hooks::WriteCtx`.
- **backbone-outbox** — `OutboxRecord::with_causation_id` and `with_version`, and, behind the new
  `write-tx` feature, `outbox::stage_in_write_tx`, which stages on the task's write transaction.
- **backbone-auth** — permissions as data (`grants`): the canonical name `<resource>:<action>`
  (`*` allowed on either half of a held permission), `AuthContext::require(permission)` and
  `require_with(permission, alternates)`, which refuse with `PermissionRequired`, and
  `AuthContext::has_permission`. `require` reads `AuthContext.permissions` and nothing else, never
  grants by role name, and allows nothing by default: an empty list holds nothing. The older
  spellings still read for one release and each use that grants access raises a deprecation signal
  (a `tracing` warning at target `backbone::auth` once per stored string, and
  `legacy_spellings_seen()`): `resource.action`, `<action>:<module>` with `admin:*` and
  `admin:<module>`, the composite action `<resource>:write` (covers create, update, restore and
  verbs, never read, delete or purge), plural resource names, and `<model>:transition:<verb>`,
  which covers verbs only, never a generic read or write. `Grants`, `GrantSource` (`load(user, unit)
  -> Result<Grants, GrantError>`) and `PermissionWaiver`, a marker a gate that admitted a request on
  a narrower rule attaches so the route layer lets it through.
- **backbone-auth** — feature `axum`: `resolve_grants` (state `GrantResolver`), a request layer that
  reads the session context (`OrgContext` or `CompanyContext`), asks the installed `GrantSource` once
  per request and publishes the result as the request's `AuthContext` (and `Grants`); `ADMIN` and
  `SUPERUSER` are written as `*:*`, a session naming no user of the tenant holds nothing, and a source
  that cannot answer is `503 grants_unavailable`. Feature `identity-grants`: `IdentityGrantSource`, the
  four-source union of assigned roles, the acting unit's membership role, direct grants and the
  identity module's direct grants (revoked, expired, suspended, soft-deleted and record-narrowed
  grants are not grants), on the request's bound connection and tenant pool, with `trusting_roles` for
  roles a composition trusts with whole modules.
- **backbone-core** — `permission`: `http::guarded(route, permission)`, `guarded_all` and
  `guarded_needs`, a per-route layer that answers `401 authentication_required` for a request with no
  `AuthContext` and `403` with the violation `permission_required` and `params.permission` for one
  that lacks the permission, before the route's extractors and handler run
  (`http::permission_refusal`, `http::unauthenticated_refusal`). `CrudPermissions` names an entity's
  permissions (`<entity>:read`, `create`, `update`, `delete`, `restore`, `purge`, with renames), and
  `BackboneCrudHandler::routes_guarded`, `read_routes_guarded` and `write_routes_guarded` guard every
  generic route: reads need `read`; create and bulk create `create`; put, patch, bulk update and
  preview `update`; an upsert `create` and `update`; delete and bulk delete `delete`; restore, restore
  bulk and restore all `restore`; hard delete, bulk hard delete and empty trash `purge`. `routes`,
  `read_routes` and `write_routes` are unchanged and check nothing.

### Changed

- **backbone-core** now depends on **backbone-auth** (no features), for `AuthContext` in the route
  layer. Not breaking for a consumer of either crate.
- **backbone-core** — a `ServiceLifecycle` hook now runs inside the write's transaction. A hook that
  uses the ORM's scoped helpers or the repository rides it; one that opens a connection of its own
  (a bare `pool.begin()`) is another transaction: it cannot see the row being written and a statement
  of it waiting for a lock the write holds waits for a commit that waits for the hook. The trait is
  unchanged, so no module needs a code change to compile.

## [3.13.0] - 2026-10-18

### Security

- **backbone-core** / **backbone-orm** — Postgres checks a foreign key without row-level
  security, so a request scoped to one company could create or move a record onto another
  company's row (and probe which ids exist). `PersistentEntity::references()` (new, defaulted
  to none) lists an entity's foreign keys as `Reference { field, table, column }`; before a
  generic create, PUT, PATCH, bulk create, bulk update or bulk PATCH stores a reference — every
  one on a create, those whose value changes on an update — the service asks the repository
  whether the row is visible on the request's own scope (`CrudRepository::reference_visible`,
  defaulted to "cannot tell"; `impl_crud_repository!` implements it with
  `backbone_orm::reference_visible`). A hidden or missing row answers 422 `reference_missing`
  on the field, the same answer a missing row gets. The schema generator emits the list.
- **backbone-core** — a write whose new row a row-level security policy refuses (a forged
  `company_id` or `org_unit_id`, SQLSTATE 42501) answered 500. It now answers 422
  `scope_refused`, naming no table or policy; a 42501 for a missing grant stays a 500.
- **backbone-core** — a 404 named the entity's full Rust type path. Every 404 now answers
  `Not found` with a `not_found` violation; the entity and id go to the debug log, and
  `CrudService::entity_name` of the generic service is the type's own name.

### Fixed

- **backbone-core** — **breaking (behaviour):** every unique violation is now 422 with a
  violation: the code a generated name carries (`uq_<table>…__<code>`, `unique` for a
  `@unique` field), else `taken` — a name without `__`, such as a service-owned tenancy index,
  included. A unique
  index with another name used to answer 409 with the raw Postgres sentence, which named the
  index. The path comes from the `Key (…)` detail, or — on a table with row-level security,
  where Postgres leaves the detail out — from the constraint name (see below).
- **backbone-core** — a constraint refusal on a table with row-level security came back with an
  empty path. The path is now read out of the generated constraint name when Postgres reports
  none, following the schema generator's naming: a foreign key `fk_<table>_<column>` (or
  `…_fk` on a link table), a field check `ck_<table>_<field>_<code>__<code>`, a row rule
  `ck_<table>_<field>__<code>`, and a unique index `uq_<table>_[<tenant keys>_]<field>__<code>`
  (leading `company_id`, `tenant_id`, `org_unit_id`, `organization_id` dropped). A name the
  generator shortened to a digest (`…_<8 hex>__<code>`) keeps an empty path. A rule constraint
  from an older generator, named after the rule's id, reads that id as its path until the
  module is regenerated.
- **backbone-core** — a row rule compared two decimals as text, since a decimal serializes as
  a string: `"50" <= "100"` was false and refused a valid row. Two texts that are both written
  as decimals now compare exactly as numbers (`"1.10" == "1.1"`); text that only looks numeric
  (`"007"`, `"1e3"`) still compares as text.
- **backbone-core** — a PATCH value the entity cannot hold answered 400 with serde's sentence
  and no violation. A wrong type is now 422 `invalid_value` on the field and a null on a field
  that may not be empty 422 `required`, the codes a create body gets for the same mistakes.
- **backbone-core** — the list routes ignored `sort_by`/`sort_order`; they now sort, through
  the same field sanitizer and allow-list as the filter grammar's `orderby` (which wins when
  both are given).
- **backbone-core** / **backbone-orm** — **breaking (behaviour):** `impl_crud_repository!` built
  its page with a struct literal, so `limit=1000` read a thousand rows, and `page=0` panicked
  on an underflow. Every generated list now builds its page with `PaginationParams::new`
  (page 0 reads as page 1, at most `PaginationParams::MAX_PER_PAGE` = 100 rows), `offset()`
  saturates, and the list routes normalize the page they report the same way. Code that read
  more than 100 rows in one `list`/`list_deleted` call must page. Restore-all and empty-trash
  now walk the trash page by page.
- **backbone-core** — a client refusal that named no rule (a plain 400, a 409) carried no code.
  Every 4xx body from the generic handlers and `service_error_response` now carries at least one
  violation: `invalid_request` (400), `not_found` (404), `conflict` (409), `invalid_value`
  (422 without a rule). A refused list request carries one too (`invalid_request`, or
  `invalid_query` for a filter or sort the database refuses — whose sentence no longer repeats
  the database's error text); `PaginatedApiResponse` gains an optional `violations` field —
  **breaking** for code that builds it with a struct literal.
- **backbone-search** — a page number of 0 underflowed the Elasticsearch offset.

## [3.12.0] - 2026-10-17

### Security

- **backbone-auth** — a session token named no tenant, and every tenant verifies with the same
  key, so a token minted in one tenant opened a session in another whose org tree holds the same
  node ids (databases seeded from the same fixtures do). `OrgIssuer::for_audience(slug)` seals
  the tenant into the standard `aud` claim, and `OrgVerifier::bind_audience(source)` /
  `CompanyVerifier::bind_audience(source)` make `org_auth` / `company_auth` refuse (401) a token
  whose `aud` does not name the request's tenant; a surface that resolves no tenant accepts only
  tokens that name none. Opt-in: an unbound verifier behaves as before. Tokens minted without a
  tenant are refused on a tenant's surface; the client's refresh mints a bound pair, so sessions
  survive a deploy. `accept_unbound_tokens(true)` (deprecated, off by default) accepts them for
  clients that cannot refresh. `OrgClaims` and `CompanyClaims` gain an `aud` field —
  **breaking** for code that builds them with a struct literal.
- **backbone-tenant** — `tenant_route` now inserts the resolved `TenantId` into the request
  extensions, and `axum_router::tenant_audience` reads it as the audience source for the guards
  above.
- **backbone-tenant** — a valid slug whose database does not exist left a registry entry behind
  on every failed build, and enough of them evicted real tenants' pools at the next successful
  request. A failed build is now removed, and only built tenants count against `max_tenants` or
  can be evicted, least recently resolved successfully first.
- **backbone-rate-limit** — **breaking:** the limiter keyed on a client-supplied
  `x-rate-limit-key` header (one shared bucket without it) and let every request through when
  the counter store failed. It now keys on the connection's peer address (`ConnectInfo`), reads
  `X-Forwarded-For` / `X-Real-IP` only from peers declared with
  `with_trusted_proxies(TrustedProxies::parse(..))` (rightmost untrusted entry), takes an
  explicit key with `with_key_extractor` (e.g. the authenticated user id), and refuses with 503
  when the store fails unless built `with_fail_mode(FailMode::Open)`. The in-memory store drops
  expired entries once it holds 10,000 keys.
- **backbone-core** — a 500 answered with the error's own text (SQL, table names, driver
  messages). Every generic handler and `service_error_response` now answers a server fault with
  a fixed sentence (`INTERNAL_ERROR_MESSAGE`) and logs the detail.

### Fixed

- **backbone-core** — restore-all and empty-trash skipped the write guard. They now load the
  trash (at most `MAX_BATCH_SIZE` rows; a larger trash is refused with 400), ask the guard and
  the lifecycle about every row as a single restore or permanent delete would, and write exactly
  those ids, all or nothing.
- **backbone-core** — **breaking (behaviour):** the generic upsert always inserted, so a retry
  duplicated the record. A create body names no record and the framework knows no natural key,
  so `POST {resource}/upsert` now answers 501 and `GenericCrudService::upsert` refuses.
  `CrudService::supports_upsert()` (default `true`) lets a hand-written service keep its own.
- **backbone-core** / **backbone-orm** — bulk create had no size cap and was not atomic: the
  repository opened a transaction and inserted outside it. It now refuses more than
  `MAX_BATCH_SIZE` items, runs the guard and hooks per item before writing, and inserts in one
  transaction on the request's own connection; a refused item rolls the batch back and is named
  (`backbone_orm::BatchItemError`, a violation path like `3/name`).
- **backbone-core** — **breaking (behaviour):** a key the DTO does not take was dropped
  silently on create, PUT, upsert, bulk create and bulk PUT. Those routes now answer 422 with an
  `unknown_field` violation per key (`StrictJsonOrForm`). The keys a record's response carries
  but no write takes (`id`, `metadata`, the timestamps) are tolerated; form bodies stay lenient.
- **backbone-core** — statuses were picked by searching error text: a duplicate answered 409 on
  create but 400 on PUT and PATCH. `CrudService::status_of` (default `None`) lets a service
  answer by error kind; `GenericCrudService` uses `service_error_status`, so every route maps
  violations to 422, validation to 400, not found to 404 and a duplicate to 409.
- **backbone-core** — a path id that is not a UUID reached the `::uuid` cast and answered 500.
  Path ids and batch ids are now checked first: 400 with an `invalid_id` violation.
- **backbone-core** — a body that could not be read answered axum's plain-text rejection.
  `JsonOrForm` now answers in the JSON envelope: malformed JSON is 400 (`malformed_body`), a
  wrong or missing value 422 with the field's path (`lines/3/amount`, `required`).
- **backbone-core** / **backbone-orm** — the trash list ignored filters and search.
  `CrudRepository::list_deleted_filtered` (generated repositories override it) carries them,
  and the ORM's trash queries search the entity's search fields.
- **backbone-core** / **backbone-orm** — bulk PUT and bulk PATCH wrote every column of the row
  they read. They now go through `CrudRepository::bulk_update_changed` (ORM
  `bulk_update_changed`), which writes only the changed columns in one transaction and fails on
  a row deleted since the read.

## [3.11.0] - 2026-10-17

### Security

- **backbone-orm** — a query-string key could reach the WHERE clause as raw SQL: the filter
  parser copied a `__base_condition` key verbatim into the query's base conditions, so any list
  or aggregate call on an entity without soft delete ran caller-supplied SQL. Base conditions are
  now crate-internal and added only by repository code; the parser and the HTTP layer drop every
  `__`-prefixed key, and field names starting with `__` are refused.
- **backbone-orm** — an `[or]` filter was joined after the base conditions without parentheses,
  so `?status[or]=active` escaped the soft-delete guard and the company fence. The WHERE clause is
  now `(base) AND (search) AND (user conditions)` on list, count, estimate, aggregate and keyset
  paths.
- **backbone-orm** — a request cancelled mid-flight returned its connection to the pool still
  carrying `app.company_id`, `app.scope_unit_ids` and the audit actor. A drop guard now resets
  the scope (or closes the connection) on every exit path of the company and org request scopes.

### Fixed

- **backbone-orm** — the org scope picked the ancestor company with the lowest id rather than
  the nearest one, so a user acting in a subsidiary could act as its parent.
- **backbone-core** — generic PATCH and PUT wrote every column back from the row read before the
  merge, so a concurrent verb's state change or a concurrent delete could be reverted. They now
  write only the columns that changed (`CrudRepository::update_changed`, default falls back to
  `update`), with a not-deleted predicate in the UPDATE; a row deleted meanwhile answers 404.
- **backbone-core** — a database not-null violation became a raw driver message; it is now a
  `required` violation on the column. Composite unique keys name their last non-scope column, and
  CHECK violations read as plain sentences keyed by their code, with the column derived from the
  generator's constraint naming. No message shows a rule identifier.
- **backbone-core** — a field that is both write-protected and moved by a state machine could not
  be written by its own transition. `PersistentEntity::state_fields()` (default empty) lists the
  fields a transition may move; outside a transition they stay refused.

### Added

- **backbone-core** — `http::service_error_response(&ServiceError)` maps violations to 422,
  validation to 400, not found to 404, duplicate or conflict to 409 and anything else to 500.

## [3.10.0] - 2026-10-17

### Changed

- **backbone-search** — **breaking:** the Elasticsearch backend (`ElasticsearchSearch` and the
  `elasticsearch` module) is behind a new `elasticsearch` feature, off by default. Its Rust client
  is only published as an alpha, and the Elasticsearch server is not open source, so a default
  build no longer pulls it in. Crates that use it add `features = ["elasticsearch"]`. The Algolia
  backend, the traits, the types and the `SearchError` variants are unchanged.

## [3.9.0] - 2026-10-16

### Added

- **backbone-outbox** — `runner::supervise(pool, cfg, publish, shutdown)` runs the relay under
  supervision: a drain error is logged with its schema and the relay restarts after a wait that
  doubles from one second to a minute (reset once a run has lasted that long), until shutdown. A
  bare `runner::run` used to end its task for good on the first hard error, with no log line,
  while events kept staging behind it.

### Changed

- **backbone-outbox** — the transport refusing records is logged once per drain pass with the
  count and the first reason; it used to be silent. Refused records still stay pending.

## [3.8.2] - 2026-10-16

### Fixed

- **backbone-orm** — an org scope requested inside a legacy company scope that sits inside the
  same org scope binds a connection of its own instead of reusing the company scope's. The
  fast path that reuses an ambient org scope now checks the current request connection is the
  one that scope bound: a nested `with_request_scope` makes its own connection current, and that
  connection carries `app.company_id` alone, so an insert under the reused scope read no acting
  unit and landed with no `org_unit_id` (the org-unit guard then refused it).
- **backbone-storage** — drops the `zip` dependency, which no code used: crates.io now serves no
  `zip` 2.x release (every one is yanked), so the requirement stopped resolving and the
  workspace could not be packaged.

## [3.8.1] - 2026-10-14

### Fixed

- **backbone-core** — a constraint refusal answers 422 through a generated repository too.
  `impl_crud_repository!` had turned every error from the inner repository into text, so the
  database error 3.8.0 maps never reached the mapping; it now converts through
  `RepositoryError::from_source`, which recovers a `sqlx::Error` however it was wrapped.

## [3.8.0] - 2026-10-14

### Changed

- **backbone-core** — a write the database refuses through a constraint that stands for a rule
  answers 422 with a violation, as a write the service refuses does, instead of 400 with the
  database's sentence. A foreign key answers `reference_missing` on the column naming a missing
  record, or `still_referenced` when a removed record is still pointed at; a CHECK, a generated
  unique index (`uq_…`) and an exclusion answer the code their constraint name carries. The
  sentence names no table or constraint. `RepositoryError` gains `Violations`, built when a
  `sqlx` error converts, and the generic service hands them to the HTTP layer.

## [3.7.0] - 2026-10-11

### Added

- **backbone-core** — `write_guard::as_transition(verb, f)` and `current_transition()`: a write
  made inside `as_transition` is a state-machine verb, and `WriteCtx.transition` names it. A
  generated guard reports a generic write that moves a state field (`state_field_verbs_only`) and
  lets a verb's write through.

## [3.6.0] - 2026-10-11

### Added

- **backbone-core** — `actor_roles`: the `ActorRoles` port a composing service installs
  (`actor_roles::install`) so a compiled `$actor.has_role(..)` rule can ask whether the writer
  holds a role. Without one installed, a role rule reads null, holds, and a warning is logged once.
- **backbone-core** — `row_rule::has_role` and `row_rule::referencing`: a role check, and the count
  of rows still referencing a row being deleted, for compiled delete-guard rules.
- **backbone-orm** — `company_scope::count_on_request_conn(sql, binds)`: one `count(*)` query on
  the request's own connection, `None` outside a request. A rule's lookup therefore runs on the
  request's database and fence, never on a pool captured when the module was built.

## [3.5.0] - 2026-10-11

### Added

- **backbone-core** — `WriteCtx` carries who is writing (`actor`, from the request's audit
  attribution; `None` for a job, a seed or an unscoped caller) and when (`at`), so a compiled
  rule can read `$actor.id` and `now()`. `WriteCtx::new(kind, before, after)` builds one.
- **backbone-core** — `row_rule`: `actor`, `at` and `changed`, and a time value that compares
  with a stored timestamp or date. `changed(before, after, fields)` lets a rule about the time
  of the write check an update only when the update changes what the rule reads.

### Changed

- **backbone-core** — `WriteCtx` is `#[non_exhaustive]`: build it with `WriteCtx::new`. Only
  the generic service constructs one today.

## [3.4.0] - 2026-10-11

### Added

- **backbone-core** — `row_rule`: the values and operators a compiled row rule computes with.
  The schema generator compiles each row rule a module declares (a condition over one row's own
  fields) into an `<Entity>RowRules` write guard built from these functions, evaluated against
  the row a create or update would store. The semantics are SQL's, so the rule and its later
  `CHECK` constraint agree: an operator over a null is null, `&&`/`||`/`!` are three-valued, and
  a rule holds unless it is definitely false; `x == null` and `x != null` test for null itself.
  A decimal serialized as text compares as a number; division by zero is null, never a panic.

## [3.3.0] - 2026-10-11

### Added

- **backbone-core** — `POST {resource}/bulk/preview`: what a bulk PATCH would do, with nothing
  written. It takes the bulk PATCH body and answers `willChange` (each row's patched fields
  before and after, secrets stripped), `unchanged` (rows already holding the values) and
  `refused` (the code and sentence the write would refuse each row with). Every row goes
  through the same steps the write takes, and one refused row does not refuse the others.
- **backbone-core** — `GenericCrudService::preview_bulk_partial_update` and the
  `CrudService::preview_bulk_partial_update` trait method (default: no dry run, answered 501).
  A preview consults the write rules quietly: a rule in shadow logs on the real write only.

## [3.2.0] - 2026-10-11

### Security

- **backbone-core** — a related row that `?include=` hydrates across modules loses its
  table's secrets too. A cross-module `@include` names only a table, so the generator cannot
  know the target's `@sensitive` fields; each generic route builder now records its entity's
  secret fields under its table (`backbone_orm::secret_registry`), and the expansion strips
  what the included table recorded.

### Added

- **backbone-core** — `http::without_secrets::<E, _>(response)`: the response body a route
  outside the generic handler (a state transition, a verb) serves for an entity's response DTO,
  with the entity's secrets stripped and its private fields kept from every caller.
- **backbone-orm** — `secret_registry::{register, secret_fields_of}`.

## [3.1.1] - 2026-10-11

### Fixed

- **backbone-orm** — a change made in a transaction a write service opens itself is recorded
  as the person who made the request, not `'system'`. The request's audit attribution reached
  only the request connection and the services that relayed it by hand; every fence binder now
  relays it too — `bind_company_on`, `bind_current_company` (also when no company is in scope,
  as under org-unit tenancy), `bind_org_scope_on`, and the statement helpers that open their own
  transaction. Outside a request it is a no-op, so jobs and seeds still record `'system'`.
  Changes captured before this release keep the actor they were recorded with.

## [3.1.0] - 2026-10-10

### Security

- **backbone-core** — a secret field is never served by a generic route, to any caller. An
  entity's `@sensitive` and `@hashed` fields (`EntityRepoMeta::secret_fields`) are stripped from
  every list, get and trash response, and from every create, update, patch, bulk, upsert and
  restore response, which previously returned the whole record. Platform callers and owners no
  longer receive them either: they shared the `@private` rule, which serves private fields to
  both. Write responses now also keep `@private` fields from every caller.
- **backbone-core** — a related row that `?include=` hydrates loses the related model's secrets
  (`EntityRepoMeta::relation_secret_fields`). The row is read raw, so a session's
  `?include=user` carried the user's password hash.
- **backbone-core** — a list, count or aggregate that names a secret field as a filter, sort,
  search column or aggregate (`token_hash[startwith]=…`, `orderby=token_hash`, `min=…`) is
  refused with 400. A substring match recovers a digest one character at a time, and `min=`
  returns one outright.

### Added

- **backbone-orm** — `EntityRepoMeta::secret_fields` and `EntityRepoMeta::relation_secret_fields`,
  both defaulting to none, which the schema generator emits from `@sensitive` and `@hashed`.

## [3.0.3] - 2026-10-10

### Fixed

- **backbone-orm** — a filter or sort on an enum column no longer fails on a tenant whose
  search path lacks the module's schema. Generated `column_types()` hints name enums without
  their schema (`task_status`), and when every compared column had a hint the catalog was never
  read, so the bare name reached SQL: `type "task_status" does not exist`. A cast naming a
  user-defined type without its schema now has the catalog read, and the catalog's qualified
  name (`lifecycle.task_status`) wins over a bare hint for the same type; the cursor sort cast
  qualifies enums the same way.

### Changed

- **backbone-orm** — asked for an estimated total (`estimate=1`), a set the planner expects to
  hold under 10,000 rows (`EXACT_COUNT_BELOW`) is counted exactly: the count is cheap there and
  the planner's figure least reliable, so a client can ask for an estimate on every list.

## [3.0.2] - 2026-10-09

### Fixed

- **backbone-authorization** — restoring a record now requires the permission to delete it.
  The action enums carry no restore of their own, and `Permission::from_action_resource` had
  mapped restore onto unrelated permissions: resetting a password (users), assigning a
  permission (roles) or updating (permissions, settings). Whoever could reset passwords could
  restore deleted users. Own restore permissions wait for the next breaking release.

## [3.0.1] - 2026-10-09

### Fixed

- **backbone-orm** — the list query binds its cursor order once, where it is decided; no
  unused assignment or needless `mut` is left behind.
- **backbone-authorization** — every public item is documented, as the crate's own
  `missing_docs` lint asks.
- **backbone-core**, **backbone-orm**, **backbone-search** — unused imports removed. With this
  the workspace builds without a code warning.

## [3.0.0] - 2026-10-08

Breaking: dependents move their requirement to `"3.0"`. A module's `From<ServiceError>` match
needs the new arm; modules regenerated with the matching schema generator have it.

### Added

- **backbone-core** — `WriteGuard`: `GenericCrudService` asks its guard about every write it
  makes (create, full and partial update, single and bulk, soft delete, restore, hard delete),
  with the stored row before and the row the write would store, before anything is persisted.
  A guard answers with violations that refuse the write and violations that only report it
  (shadow, logged under `backbone::write_guard`). `with_guard` installs one; without one every
  write is allowed (`AllowAll`), so behaviour is unchanged until a guard is installed.
- **backbone-core** — `Violation { path, code, params, message }`, and `ApiResponse::violations`
  beside the existing error sentence.
- **backbone-core** — `CrudService::violations_of`: the generic HTTP handlers answer a write
  refused for named reasons with 422 and its violations.

### Changed

- **backbone-core** — `ServiceError::Violations(Vec<Violation>)` is a new variant, so an exhaustive
  match on `ServiceError` must handle it. The generic write guard's refusals (a field that is not
  writable, a field the entity does not have) now arrive as one violation per field, codes
  `field_not_writable` and `unknown_field`; their message text is unchanged.

## [2.7.36] - 2026-10-03

### Fixed

- **backbone-orm** — a generic list, count or aggregate filter now compares a typed column as
  its own type even when the entity's generated `column_types()` carries no hint for it. Filter
  values are bound as text, and PostgreSQL refuses `boolean = text`, `uuid = text`,
  `timestamptz >= text` and the like; the cast came only from the generated hints, which never
  covered booleans or numbers, covered only uuids named `id`/`*_id`, and covered temporal columns
  only in modules generated after the generator learned them. When a comparison is left without a
  cast, the repository now reads the table's column types from `pg_catalog` (one lookup, on the
  request's connection) and fills the gaps; a generated hint still decides its own column.
- **backbone-orm** — `field[between]=low,high` and `field[notbetween]=…` bind both bounds (they
  bound none and failed on every call) and cast them like any other comparison; `field[or]=…`
  takes the column's cast and enum normalization like `eq`.

## [2.7.35] - 2026-09-30

### Changed

- **Licensing** — every crate is licensed `MIT OR Apache-2.0`, with `LICENSE-MIT` and
  `LICENSE-APACHE` at the workspace root. `backbone-maintenance` moves from `MIT` to the
  dual license.
- **Distribution** — every crate is published to crates.io. Each crate's `version` now
  carries the release version instead of the frozen extraction value (`2.0.0`, `0.1.0`,
  `0.2.0`), and every dependency between member crates asks for that version.

### Fixed

- **Release workflow** — `[workspace.metadata.release].version` had stayed at `2.7.25`
  while tags moved on to `v2.7.34`, so the workflow refused every tag from `v2.7.26`
  onward before its build-and-test step ran: those tags carry no GitHub Release and
  were never tested by it. The field is back in step with the latest tag.

### Added

- `scripts/check-release-version.sh` — with a tag, checks the field equals it (the
  release workflow now calls this); without one, checks the field is not behind the
  latest release tag. Both forms also check that every crate and every dependency
  between member crates carries the field's version. The test workflow runs the
  no-argument form on every push and pull request.
- `scripts/set-release-version.sh <version>` — writes the release version to the field,
  every crate, and every member-to-member dependency in one step.
- The release workflow refuses a tag whose commit is not on `main`, since such a
  commit never went through the test workflow.

## [2.7.34] - 2026-09-30

### Added

- **backbone-orm** — `org_scope::fetch_all_rows_scoped` and `org_scope::fetch_one_row_scoped`:
  the tenant-agnostic set/single-row read twins of `execute_scoped`. They ride the
  request-dedicated connection when one is bound (carrying whatever fence variables the
  composing service's scope set) and fall back to a plain pool fetch otherwise, inventing no
  scope. Reads that must ride the request connection but owe no company predicate reach for
  these instead of the company-scoped helpers.

## [2.7.23] - 2026-09-15

### Added

- **backbone-core** — `GET /api/v1/{collection}/{id}/history`: what has been recorded about one
  record. The framework does not learn that an audit module exists — it defines a `HistoryProvider`
  trait and reads an optional one from the request extensions, so a composing service installs a
  provider (or does not, and the route says so). Three outcomes are kept deliberately distinct,
  because collapsing any two of them renders as "nothing ever happened to this record": no provider
  installed answers 501; a table with no capture trigger answers `audited: false` with a null entry
  list; an audited table answers `audited: true` with its entries, where an empty list genuinely
  means nothing changed. The record is keyed by the schema-qualified table the repository names
  itself by — the same string the capture trigger writes as `subject_type` — rather than by the
  mount path, which would return an empty history whenever a route segment and a Postgres schema
  disagreed. `CrudRepository`/`CrudService` gained a `table_name()` for this, defaulting to `None`
  so anything that cannot name a table has no history rather than a wrong one.

### Fixed

- **backbone-orm** — the aggregate endpoint rejected every numeric column, which is the set it
  exists for. Its allow-list was built from `EntityRepoMeta::column_types()`, which looks like a
  column list and is not one: it carries only the columns the filter parser must CAST (uuids and
  enums), so `numeric` columns are absent from it by design. Column names are now resolved against
  `information_schema.columns`, which is complete, carries the real type for the numeric check, and
  cannot drift from the table the query runs against. The security property is unchanged — the
  resolved name is the catalog's own string, never the caller's. Costs one catalog read per
  aggregate request; deliberately not cached, so a column added by a migration is usable without
  restarting the service.

## [2.7.22] - 2026-09-15

### Added

- **backbone-core / backbone-orm** — `GET /api/v1/{collection}/aggregate` on the generic CRUD
  router, so every entity gains it at once. Takes the list endpoint's own filter and search syntax
  plus `group_by` and `sum`/`avg`/`min`/`max`, and answers with one entry per distinct group and the
  overall total together. Groups and total come from a single `GROUP BY GROUPING SETS ((col), ())`
  statement, which is also what keeps them consistent — a separate total query could observe a
  different set of rows. `GROUPING()` is what makes a null group key representable: the rows whose
  group column is null and the overall total both carry a null key, and nothing else distinguishes
  them. Reductions cross the wire as strings, because Postgres `numeric` carries more precision than
  a JSON double and money columns are exactly where that would show. Group and reduction column
  names are resolved against the entity's declared columns and the declared key is what reaches the
  SQL, so a caller's string is never escaped into an identifier position — it either matches a real
  column or is refused. The group count is capped and the response says `truncated` when it was, so
  a partial chart is never mistaken for a complete one. The `CrudRepository` default returns an
  error rather than zeros: a repository that cannot group says so, instead of rendering an empty
  chart that reads as a real answer about an empty table.

### Fixed

- **backbone-core** — `GET /api/v1/{collection}/count` ignored the filters it was sent and answered
  with the whole-table active count. The route mounted a handler with no query extractor at all, so
  the query string never arrived, and the count below it had no condition beyond the soft-delete
  guard. The filtered count now delegates to the list path, whose total is already built from the
  same where-clause as its data query, so the two cannot drift apart again — a second implementation
  of filter parsing is how they drifted in the first place. Filter normalization is now one function
  shared by both endpoints; previously it lived inline in the list handler, so the count path would
  have read `fields=` as a column predicate. A malformed filter on `/count` is now a 400 rather than
  a 500, which only became reachable once the filters were read at all.

## [2.7.20] - 2026-09-14

### Changed

- **backbone-outbox** — the outbox estate moves from the company axis to the org-unit axis
  (ADR-0029). `migrate` installs an `org_unit_id` column, carries existing rows over from
  `company_id` (the org spine copied company ids verbatim, so the two are the same value for any row
  staged before the re-key), and stamps a staged row with `app.acting_unit_id` through a BEFORE
  INSERT trigger — `stage` does not name the column, so no producer changes. The RLS fence now reads
  the session's entitlement union (`app.scope_unit_ids`) in the shape the tenancy decorator installs
  everywhere else, and the company-keyed policy and its index are retired. The whole policy swap runs
  in one implicit transaction: `CREATE POLICY` has no IF NOT EXISTS so the drop must come first, but a
  table under FORCE RLS with no policy denies everything, and no other session may observe that gap.
  The relay's `current_user = 'metaphor_relay'` bypass is unchanged, so delivery stays cross-tenant.
  `OutboxRecord` still carries `company_id`: removing it is a breaking change across every producing
  module and belongs to the API-surface retirement, not here.

## [2.7.19] - 2026-09-13

### Fixed

- **backbone-orm** — a generic `create` no longer overrides column defaults. The insert named no
  columns and selected every column of the row type, so a column the entity does not know about
  arrived as an explicit NULL, and an explicit NULL is not an absent value: it beats the DEFAULT.
  Composition-installed tenancy (ADR-0029) defaults `org_unit_id` from the acting unit, so generic
  creates over a scoped table wrote NULL and the write-path guard refused them. The insert now names
  only the columns the payload carries; a column sent as an explicit JSON null is still written as
  NULL. A serialized field with no matching column is now an error that says so, where it was
  silently discarded before.
- **backbone-orm** — a nested `with_org_request_scope` no longer costs a connection and a stack
  frame. When a request connection is already bound, the incoming scope is exactly the ambient one,
  and the pool is the same, the call reuses what is there rather than acquiring a second connection
  and re-running the binds. The scope's own machinery moved behind a boxed future as well, so a
  nesting level costs a pointer instead of the whole slow path's locals — two levels used to consume
  about 1.23 MB and abort a 2 MB worker mid-delivery; four levels now fit in 1 MB.
- **backbone-outbox** — a transport that gives up can say so. `OutboxError::Exhausted` marks the row
  dead — visible, not published, and re-emittable — instead of the two options that both lost work
  silently: answering `Ok`, which reported a delivery that never happened, or answering `Publish`,
  which re-handed the same doomed record forever. Dead rows are excluded from the drain, counted by
  `outbox::dead_count`, listed by `relay::list_dead`, and revived by `relay::reemit`. Index names are
  also truncated the way Postgres truncates them, and `migrate` refuses a schema name whose two index
  names would collapse into one rather than dropping the index it just created.

## [2.7.18] - 2026-09-11

### Added

- `backbone-orm`: tenant-agnostic scoped-execute twins in `org_scope` — `execute_scoped` and
  `fetch_optional_row_scoped` ride the request-dedicated connection when one is bound (carrying
  whatever fence variables the composing service's scope set) and otherwise execute plainly on
  the pool. Unlike `execute_unit_scoped` they invent no scope: tenant-agnostic modules
  (ADR-0029) call these for their hand-written SQL so their inserts land on the connection the
  composer's fence variables are set on, without the module naming a unit or a company.
- `backbone-orm`: the audit-attribution channel of data-change audit capture (ADR-0025) — a
  `RequestAuditContext` (actor, correlation id, client IP, user agent, HTTP method, resource
  path) binds six `app.*` session variables on the request-dedicated connection through
  `with_org_request_scope_and_audit`, the audited twin of `with_org_request_scope`, so the
  composed auditlog module's capture triggers read WHO made a change and WHERE it came from
  off the same connection every write of the request rides. All six are
  empty-string-when-unset on the wire (every reader wraps them in `nullif(...)`, so unset
  reads NULL — the capture function's `'system'` actor fallback reads exactly that), and the
  scope's reset discipline clears fence AND audit variables unconditionally before the
  connection returns to the pool. `RequestAuditContext::bind_on` is the transaction twin for
  hand-written write services, beside `bind_org_scope_on`.
- `backbone-auth`: `org_auth` populates that context off the proven token and the request —
  the actor is the signed `sub`, never client-asserted; the correlation id is honored from
  `X-Correlation-ID` (normalized to bounded visible ASCII) or minted as a UUID, and the same
  value is echoed on the response, making it the join key between a response, its logs, and
  its audit rows. The client IP is the first `X-Forwarded-For` entry the edge proxy reported.
- `backbone-orm`/`backbone-auth`: DSN-gated live proofs of the channel — the org scope test
  proves the six variables ride the request connection (a row-level trigger on a scoped
  insert reads the bound actor and correlation id) and clear afterwards; the org session
  proof drives a guarded write end to end and pins that the audit row's correlation id equals
  the response header, for both a caller-supplied and a minted id.

## [2.7.17] - 2026-09-08

### Added

- `backbone-orm`: the org request scope binds a third session variable,
  `app.acting_unit_id` (ADR-0029's composition-installed tenancy). Decorated tables carry the
  column DEFAULT `nullif(current_setting('app.acting_unit_id', true), '')::uuid`, so an INSERT
  inside a scope that omits `org_unit_id` lands on the session's acting node; outside a scope
  the DEFAULT resolves NULL and the insert fails loud — on a fenced table the RLS `WITH CHECK`
  rejects it (42501) before the NOT NULL constraint would (23502), and on a bypassed path the
  NOT NULL fires. `with_org_request_scope` sets all three fence variables
  (`app.scope_unit_ids`, the legacy `app.company_id`, `app.acting_unit_id`) and resets all
  three when the connection returns to the pool; the transaction twin `bind_org_scope_on`
  binds the same trio transaction-locally.
- `backbone-orm`: `OrgScope::for_company_unit(unit)` — a single-company scope constructor for
  composition seams that cannot run the resolver because the request already pinned the node.
  Precondition on record: `unit` must be a COMPANY node (the constructor sets the legacy
  `app.company_id` verbatim; a branch handed here binds a legacy variable matching no fenced
  row and fails closed on not-yet-stripped tables). The scope ids are exactly `[unit]` — no
  root-shared rows, no sibling subtrees — fail-narrow like `execute_unit_scoped`.
- `backbone-auth`: the live org-session proof (`tests/org_session_live.rs`, gated on
  `BACKBONE_AUTH_ORG_DSN`) extends to the acting-unit DEFAULT: its scratch table now carries
  the exact DEFAULT the tenancy decorator installs, and a second proof pins the full
  inventory — insert-without-column auto-fills under a resolved scope and under
  `for_company_unit`; an explicit `org_unit_id` in scope always overrides the DEFAULT; the
  unscoped insert fails loud (42501/23502); and inside a scope exactly the three fence
  variables are set on the connection inserts actually ride.

## [2.7.16] - 2026-09-08

### Added
- `backbone-auth`: the org session's legacy company twin. `OrgClaims` and `OrgContext` gain
  `company_id` / `legacy_company_id` (optional), and `OrgIssuer::issue_access`/`issue_refresh`
  take a `legacy_company: Option<Uuid>` argument (ADR-0027/0028 transition). While the re-key
  sweep runs, one credential must open both the org-tree guard and the company guard — surfaces
  flip surface by surface, so the issuing service seals the acting node's legacy company beside
  its org unit (the spine copies company ids verbatim; the twin equals `org_unit_id` whenever the
  acting node is a company). The twin is omitted from the wire entirely when `None`, keeping
  org-only mints byte-compatible with pre-twin tokens. New contract: one twin-claim mint passes
  both `OrgVerifier` and `CompanyVerifier`, its refresh twin passes neither, and an org-only
  mint never opens a company-guarded surface.

## [2.7.15] - 2026-09-07

### Fixed
- Test infrastructure: the tenant-router live proof compiles again — its `OrgClaims` struct
  literal predates the token-purpose (`typ`) field added in 2.7.14 and was missing the member
  (E0063). The proof's minted tokens are deliberately typless: the typless-legacy acceptance is
  part of what the proof carries. The 2.7.14 tag was published with this file broken (its
  release lane failed before publishing); pin 2.7.15 instead.

## [2.7.14] - 2026-09-07

### Added
- `backbone-auth`: the org session issuer (`backbone_auth::org::OrgIssuer`, feature `axum`) — the
  mint twin of `OrgVerifier` (ADR-0027/0028). An org session is born in exactly one place: the
  issuing service resolves the acting unit and entitlements from the tenant's own data
  (membership tables, the org spine) and seals them into a signed token; a client never states
  its org unit. `org_unit_id` is a required argument, mirroring the guard's 401-on-absent claim —
  a token that cannot name its node is never minted. HS256 and RS256 constructors;
  `issue_access`/`issue_refresh` mint the pair with a `typ` claim discriminating them.
- Test infrastructure: a live end-to-end proof of the issuance chain (`backbone-auth`
  `tests/org_session_live.rs`, gated on `BACKBONE_AUTH_ORG_DSN` against a disposable database).
  It builds the minimal org spine, mints with `OrgIssuer`, and drives the real guard through
  `tower::ServiceExt::oneshot`: the access token passes and the handler's fenced read returns
  exactly the entitlement-union rows (subtree + entitled sister + root, parent company
  excluded), the refresh twin of the same session is 401, an access token naming a unit the
  tree does not hold is 403, and no token is 401. The no-database contract for guard and issuer
  round-trips lives in `tests/org_guard.rs`.

### Fixed
- `backbone-auth`: token-purpose (`typ`) discipline on both HTTP guards. `CompanyClaims` and
  `OrgClaims` now read an optional `typ` claim, and a present value other than `"access"` fails
  verification: a refresh token — valid signature, longer life — could previously open a scoped
  session on `company_auth`/`org_auth` routes. Tokens minted before `typ` existed carry no claim
  and stay accepted.

## [2.7.13] - 2026-09-07

### Added
- `backbone-tenant`: host→tenant resolution (`backbone_tenant::resolve`). `HostResolver` maps a
  request's host to its tenant — `{slug}.<product-domain>` subdomains, an optional custom-domain
  map for enterprise domains, and a development-only header override that a production resolver
  refuses loudly (403) rather than ignoring. The slug law matches the provisioner's
  database-name law, so every resolved tenant id is safe to interpolate downstream.
- `backbone-tenant`: the tenant-routing middleware (feature `axum`, `backbone_tenant::axum_router`).
  `tenant_route` resolves the request's tenant, gets-or-builds its runtime through
  `TenantRegistry`, and attaches the runtime — and, via the `ProvidesDatabase` hand-off, its
  tenant-dedicated `PgPool` — to the request extensions. A host that names no tenant is 404 and a
  tenant whose database cannot be built is 503; there is no fallback tenant.
- `backbone-auth`: org-tree session guard (feature `axum`, `backbone_auth::org`). The org twin of
  `company_auth`: the acting org unit comes off a signed Bearer token (`org_unit_id` required,
  `entitled_units` optional), the session's scope is resolved over the request's tenant pool (the
  one `tenant_route` inserted), and the whole downstream handler runs inside
  `with_org_request_scope`. A token naming a unit outside this tenant's tree is 403 — identity
  without tenancy is not access.
- `backbone-tenant`: `PgPoolFactory::connect_as` — connect tenant runtime pools as a
  least-privilege login instead of the provisioning admin. Without it the pool connects as the
  admin user, and superusers bypass row-level security: the fence would enforce nothing.
- Test infrastructure: a live end-to-end proof (`backbone-tenant` `tests/router_live.rs`, gated on
  `BACKBONE_TENANT_ROUTER_DSN`) — two real tenant databases provisioned through
  `TenantProvisioner`, one axum app over both, asserting per-tenant fence visibility, the
  cross-tenant 403, entitlement-union widening, and fail-closed routing/auth.

### Fixed
- Test infrastructure: the live RLS/org-scope suites mint a per-run database role instead of a
  fixed name — a fixed role breaks every later run on shared dev clusters (`DROP ROLE` fails while
  the role holds grants in another database). The release lane runs against a Postgres service so
  the workspace's live suites (outbox mechanics/relay/migrations, ORM fence proofs, tenant
  provisioning) actually execute before a release is published.

## [2.7.12] - 2026-09-07

### Changed
- `backbone-outbox`: **breaking** — `OutboxRecord::new` now takes a required `company_id: Uuid`
  (4th arg), the `stage()` INSERT + `migrate()` table template carry a `company_id` column, and the
  relay reads it. This lets each module's `outbox_events` table be fenced by tenant (ADR-0011).
  Callers must pass the owning company; modules that don't bump to this tag are unaffected (they pin
  the older tag).
- `backbone-core`: re-export `PaginatedApiResponse`, `BatchIdsRequest`, `BulkUpdateItem`,
  `BulkPatchItem`, and `BulkPatchRequest` from the crate root (previously only reachable
  via `backbone_core::http::…`).

### Added
- `backbone-orm`: org-tree request scope (`backbone_orm::org_scope`) for the entitlement-union RLS
  fence. `resolve_org_scope` derives a session's entitled org-unit ids from the organization spine
  (union of subtrees + the root node) plus the legacy governing company id;
  `with_org_request_scope` carries both fence variables (`app.scope_unit_ids`, `app.company_id`)
  on a request-dedicated connection for the whole request and clears them before pool return;
  `bind_org_scope_on` is the transaction-local twin; `execute_unit_scoped` is the statement-level
  fence for single-node writes outside a request scope. Generated repositories need no changes —
  the scope binds the same request connection the existing scoped helpers route onto.
- `backbone-core`: relation expansion on read endpoints. `list` and `get_by_id`
  accept `?include=<rel>` (alias `?with=`) to hydrate declared to-one relations,
  injecting each related row as a sibling object keyed by the relation name.
  Comma-separated; only relations an entity declares are honored and unknown
  names are ignored. Expansion is **batched** — one `WHERE id = ANY(...)` per
  relation across all rows in the page (no N+1) — and the target table is taken
  from generator-emitted metadata, never client input, so it is not an injection
  vector. Entities opt in via a new defaulted `backbone_orm::EntityRepoMeta::relations()`
  hook returning `(relation_name, target_table, local_fk_field)` tuples; the
  generated Postgres repos hydrate via `backbone_orm::fetch_by_ids_as_json`
  (newly exported). Expanded objects have their top-level keys camelCased to read
  consistently with the response. Runs **after** field-security and **before**
  sparse projection. *v1 limitation:* the expanded object is the raw related row,
  **not** run through the target's response DTO or its `@private` field-security —
  do not enable `?include=` for a target that has private fields. Defaults are
  no-ops, so entities that don't override `relations()` are unaffected.
- `backbone-core`: field-level security (`@private` / `@owner`) on the read
  endpoints (`list`, `get_by_id`, `list_deleted`, `get_deleted_by_id`).
  `backbone-orm::EntityRepoMeta` gains two defaulted hooks — `private_fields()`
  (response JSON keys, camelCase, visible only to the row owner or platform/root)
  and `owner_field()` (the response key holding the owner/tenant id). A new
  `backbone_core::AccessScope` enum (`Platform` | `Tenant(String)`) is read from
  an axum `Extension`, injected by the application's auth middleware: `Platform`
  sees every field; `Tenant(id)` sees `@private` fields only when the row's
  `@owner` equals `id`; an absent scope **fails closed** (private fields stripped).
  Security runs **before** sparse projection, so the visibility ceiling always
  beats a `?fields=` request. Defaults are no-ops — entities that don't override
  the hooks behave exactly as before. (`backbone-orm` is now a normal dependency
  of `backbone-core`, not dev-only.)
- `backbone-core`: optional OpenAPI/Swagger support behind a default-off `openapi`
  feature. Enabling it derives `utoipa::ToSchema` on the shared HTTP envelope/request
  types (`ApiResponse`, `PaginatedApiResponse`, `PaginationResponse`, `BulkResponse`,
  `BulkCreateRequest`, `UpsertRequest`, `BatchIdsRequest`, `BulkUpdateItem`,
  `BulkPatchItem`, `BulkPatchRequest`, `FilterOptions`, `SortOrder`, `ListQueryParams`,
  `ListRequest`, `PaginationRequest`) and exposes `openapi::BackboneComponents`, a
  reusable `utoipa::OpenApi` document of the non-generic component schemas that
  downstream entity crates merge into their own spec. The default build is unchanged —
  no `utoipa` in the dependency graph without the feature.
- `backbone-core`: a multi-file `docs/` set — `architecture.md`, `usage.md`,
  `api-reference.md` (all 21 endpoints, query grammar, response envelopes, status
  codes), `configuration.md`, `openapi.md` (utoipa + Swagger UI guide), an index
  `README.md`, and a copy-paste `openapi.template.yaml` (OpenAPI 3.1) for teams not
  wiring utoipa.
- `backbone-core`: sparse fieldsets on read endpoints. `list`, `get_by_id`,
  `list_deleted`, and `get_deleted_by_id` accept `?fields=a,b,c` to project each
  response object down to the requested top-level keys plus the always-on `id`,
  letting clients trim response payloads. Field names are comma-separated and
  whitespace-trimmed; unknown keys are ignored and an absent/empty value returns
  every field. `fields`, `include`, and `with` are reserved response-shaping
  query keys — stripped from the filter map before it reaches the repository, so
  they never leak into the `WHERE` clause.

### Fixed
- `backbone-orm`: test target builds again on current chrono (`NaiveDateTime::from_timestamp_opt`
  was removed upstream; the query-builder tests now use `DateTime::from_timestamp`).

## [2.3.0]

### Added
- `backbone-core`: atomic batch operations across the CRUD stack (HTTP handlers,
  `CrudService`, persistence traits, the `impl_crud_repository!` macro, and
  `backbone-orm::GenericCrudRepository`). Each runs inside a single transaction
  with all-or-nothing semantics — if any id is missing or already in the target
  state, the whole batch is rolled back and no rows are written. New endpoints:
  - `PUT  {collection}/bulk` — full-update many (`[{ "id", ...fields }]`)
  - `PATCH {collection}/bulk` — partial-update many; accepts a shared
    `{ ids, patch }` shape or a per-id `{ items: [{ id, patch }] }` shape
    (auto-detected via untagged deserialization)
  - `POST {collection}/delete/bulk` — soft-delete many by id (`{ "ids": [...] }`)
  - `POST {collection}/restore/bulk` — restore many soft-deleted by id
  - `POST {collection}/restore/all` — restore every soft-deleted entity
  - `DELETE {collection}/trash/bulk` — permanently delete many trashed by id
- `backbone-core`: `MAX_BATCH_SIZE` (1,000) public constant, enforced at both the
  HTTP layer (`400 Bad Request`) and the service layer (so gRPC / internal callers
  get the same bound). Lifecycle hooks and CRUD events fire per affected entity,
  mirroring the single-row methods — including `restore_all`, which now emits a
  `Restored` event per restored entity.
- `backbone-core`: batch behaviour hardening — id-list operations (soft-delete,
  restore, permanent-delete) de-duplicate ids before the `IN (...)` query so a
  repeated id no longer fails the whole batch; bulk update / partial-update reject
  a request that maps the same id twice with a clear `400`; `bulk_permanent_delete`
  relies on the repository's atomic in-trash check rather than a redundant,
  race-prone per-id pre-validation pass.

## [2.2.2]

### Changed
- `backbone-core`: list/query CRUD handlers (including `list_deleted`) now reject
  requests that page beyond a fixed offset depth with `400 Bad Request` instead
  of running an expensive deep `OFFSET` scan. The page size is clamped to
  `MAX_PER_PAGE` (100) before computing the offset, and any request whose
  effective offset exceeds `MAX_PAGINATION_OFFSET` (10,000 — ~100 pages at max
  size) is reported as `Result set too deep: offset ... exceeds the maximum of
  10000. Please add filters to narrow your search.` `MAX_PER_PAGE` and
  `MAX_PAGINATION_OFFSET` are exposed as public constants.

## [2.2.1]

### Changed
- `backbone-core`: list/query CRUD handlers now return `400 Bad Request` instead
  of `500 Internal Server Error` when a request supplies an unknown filter or
  sort key. Such params are injected as column names, so a typo or stray
  camelCase param (e.g. `sortOrder`) surfaces as a Postgres
  `column "..." does not exist` (SQLSTATE 42703) or `invalid input syntax`
  error — these are now classified as client faults and reported as
  `Invalid query parameter or filter: ...`.

## [2.2.0]

### Added
- `backbone-core`: `extractors::JsonOrForm<T>` request body extractor that accepts
  either `application/json` or `application/x-www-form-urlencoded` bodies,
  defaulting to JSON when the `Content-Type` is absent or unrecognized.

### Changed
- `backbone-core`: `BackboneCrudHandler` now decodes create, update, partial
  update, upsert, and bulk-create bodies via `JsonOrForm`, so all generated CRUD
  endpoints accept JSON **and** form-encoded payloads with no handler changes.

## [2.0.0]

### Release model
- Introduce monorepo versioning (`[workspace.metadata.release].version`) and
  tag-driven releases (`v<version>`). Downstream consumers should pin via
  `tag = "v2.0.0"` instead of `branch = "main"`.

### Contents at this release
- `backbone-auth`, `backbone-authorization`, `backbone-cache`, `backbone-core`,
  `backbone-email`, `backbone-health`, `backbone-messaging`,
  `backbone-observability`, `backbone-orm`, `backbone-queue`,
  `backbone-rate-limit`, `backbone-search`, `backbone-storage` — extracted
  from `monorepo-backbone` as independent member crates; source byte-for-byte
  unchanged from the monorepo.
- `backbone-graphql`, `backbone-jobs` — new in this workspace.
