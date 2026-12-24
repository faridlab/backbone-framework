//! HTTP request idempotency via the `Idempotency-Key` header.
//!
//! A self-contained Axum middleware that makes mutating client requests replay-safe: a client that
//! retries a `POST /pos-sales` (network blip, timeout) with the same `Idempotency-Key` gets the
//! *same* response back and the write is applied **once**, not duplicated.
//!
//! Dedup scope: `(company_id, key)`, or `(user, key)` when the token names no company. Both are
//! proven from the signed Bearer token (this middleware decodes it itself, so it can run as an
//! OUTER layer — no need to mount inner to `company_auth`). The key is the client-supplied
//! `Idempotency-Key` header (a UUID per intent).
//!
//! Semantics:
//! - Only mutating methods (`POST`/`PUT`/`PATCH`/`DELETE`) carrying the header are deduped; all
//!   others pass through untouched.
//! - The key is claimed **before** the handler runs. A retry that arrives while the first request
//!   still runs gets `503` with `Retry-After`, code `idempotency_key_in_use`. It is not a `409`,
//!   which clients read as a conflict with the stored record.
//! - Only **2xx** responses are stored + replayed. Any other answer gives the key back, and so does
//!   a request dropped before it answered (the client hung up): the next attempt re-runs the
//!   handler. A handler dropped between its commit and its answer can therefore still be repeated.
//! - A key whose process died is taken over after [`CLAIM_MINUTES`].
//! - When the key cannot be claimed because the database fails or [`migrate`] did not run, the
//!   answer is `503` and the handler does not run: the client asked for a write that happens once.
//! - A request with the header but no/invalid token passes through (so `company_auth` returns its
//!   normal 401 — we don't cache auth failures).
//!
//! Storage: `public.idempotency_requests` (created by [`migrate`]). No RLS — the table is filtered
//! explicitly by the proven scope, so a caller can only dedup its own keys.

use axum::{
    body::{to_bytes, Body, Bytes},
    extract::{Request, State},
    http::{header, HeaderValue, Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    Json,
};
use sqlx::PgPool;
use uuid::Uuid;

use crate::company::CompanyVerifier;

/// How long a request may hold its key without an answer before a retry takes the key over.
/// Longer than any request should run: a takeover while the first still runs is a second write.
const CLAIM_MINUTES: i32 = 5;

#[derive(Clone)]
pub struct IdempotencyState {
    pub verifier: CompanyVerifier,
    pub pool: PgPool,
}

impl IdempotencyState {
    pub fn new(verifier: CompanyVerifier, pool: PgPool) -> Self {
        Self { verifier, pool }
    }
}

/// Create the `public.idempotency_requests` table, or bring one made by an earlier version up to
/// date. Idempotent. Run once at startup.
///
/// # Errors
/// Returns the database's error when a statement fails.
pub async fn migrate(pool: &PgPool) -> Result<(), sqlx::Error> {
    // A row without a status is a claim: its request has not answered yet. `company_id` holds the
    // caller's scope, see `scope_of`.
    sqlx::raw_sql(
        r"CREATE TABLE IF NOT EXISTS public.idempotency_requests (
              company_id  uuid        NOT NULL,
              key         text        NOT NULL,
              status_code int,
              body        text,
              created_at  timestamptz NOT NULL DEFAULT now(),
              claim       uuid,
              PRIMARY KEY (company_id, key)
          );
          ALTER TABLE public.idempotency_requests
              ADD COLUMN IF NOT EXISTS claim uuid,
              ALTER COLUMN status_code DROP NOT NULL,
              ALTER COLUMN body DROP NOT NULL;",
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// The idempotency middleware. Mount as an outer layer via
/// `from_fn_with_state(IdempotencyState::new(verifier, pool), idempotency_middleware)`.
pub async fn idempotency_middleware(
    State(st): State<IdempotencyState>,
    req: Request,
    next: Next,
) -> Response {
    // Only mutating methods opt in.
    if !matches!(
        *req.method(),
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    ) {
        return next.run(req).await;
    }
    // Only when the client sent a key.
    let key = match req
        .headers()
        .get("idempotency-key")
        .and_then(|v| v.to_str().ok())
    {
        Some(k) => k.to_string(),
        None => return next.run(req).await,
    };
    // Pass through if the token is absent/invalid — let the inner guard 401.
    let Some(scope) = scope_of(&st.verifier, &req) else {
        return next.run(req).await;
    };

    // Taking the key, giving it back and storing the answer run in tasks of their own, which finish
    // when the client hangs up: half done, they would leave the key held with nobody to free it.
    let claiming = tokio::spawn(claim_key(st.pool.clone(), scope, key));
    let claim = match claiming.await.map_err(anyhow::Error::from) {
        Ok(Ok(Claimed::Now(claim))) => claim,
        Ok(Ok(Claimed::Answered(code, body))) => return replay(code, body),
        Ok(Ok(Claimed::InUse)) => {
            return try_later(
                "idempotency_key_in_use",
                "a request with this key is still running",
            )
        }
        Ok(Err(error)) => return unclaimed(&error.into()),
        Err(error) => return unclaimed(&error),
    };

    // Dropping `claim`, here or when the client hangs up, gives the key back.
    let resp = next.run(req).await;
    if !resp.status().is_success() {
        if let Err(error) = tokio::spawn(claim.release()).await {
            tracing::error!(%error, "giving an idempotency key back failed");
        }
        return resp;
    }
    let (parts, body) = resp.into_parts();
    match to_bytes(body, usize::MAX).await {
        Ok(bytes) => {
            let storing = tokio::spawn(claim.answer(parts.status, bytes.clone()));
            if let Err(error) = storing.await {
                tracing::error!(%error, "storing the answer of an idempotent request failed");
            }
            Response::from_parts(parts, Body::from(bytes))
        }
        Err(error) => {
            tracing::error!(%error, "a write succeeded but its answer could not be read");
            claim.keep();
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

/// Whose keys these are: the token's company, or its user when it names none.
fn scope_of(verifier: &CompanyVerifier, req: &Request) -> Option<Uuid> {
    let token = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|raw| {
            raw.strip_prefix("Bearer ")
                .or_else(|| raw.strip_prefix("bearer "))
        })?;
    let claims = verifier.verify_session(token)?;
    // A user id need not be a UUID, and must never equal a company's: it is hashed into one.
    let user = || {
        Uuid::new_v5(
            &Uuid::NAMESPACE_OID,
            format!("user:{}", claims.sub).as_bytes(),
        )
    };
    Some(claims.company_id.unwrap_or_else(user))
}

fn replay(code: u16, body: String) -> Response {
    let mut replay = Response::new(Body::from(body));
    *replay.status_mut() = StatusCode::from_u16(code).unwrap_or(StatusCode::OK);
    let headers = replay.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    headers.insert("idempotent-replay", HeaderValue::from_static("true"));
    replay
}

fn try_later(code: &str, message: &str) -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        [(header::RETRY_AFTER, "1")],
        Json(serde_json::json!({ "error": code, "message": message })),
    )
        .into_response()
}

fn unclaimed(error: &anyhow::Error) -> Response {
    tracing::error!(%error, "could not claim an idempotency key");
    try_later(
        "idempotency_unavailable",
        "the request could not be protected against running twice",
    )
}

enum Claimed {
    /// This request holds the key and must run.
    Now(Claim),
    /// An earlier request answered with this status and body.
    Answered(u16, String),
    /// An earlier request holds the key and has not answered.
    InUse,
}

async fn claim_key(pool: PgPool, scope: Uuid, key: String) -> Result<Claimed, sqlx::Error> {
    let id = Uuid::new_v4();
    let claimed = sqlx::query(
        r"INSERT INTO public.idempotency_requests AS held (company_id, key, claim)
          VALUES ($1, $2, $3)
          ON CONFLICT (company_id, key) DO UPDATE SET claim = EXCLUDED.claim, created_at = now()
          WHERE held.status_code IS NULL AND held.created_at < now() - make_interval(mins => $4)",
    )
    .bind(scope)
    .bind(&key)
    .bind(id)
    .bind(CLAIM_MINUTES)
    .execute(&pool)
    .await?;
    if claimed.rows_affected() == 1 {
        return Ok(Claimed::Now(Claim {
            pool,
            scope,
            key,
            id,
            held: true,
        }));
    }
    let answer = sqlx::query_as::<_, (Option<i32>, Option<String>)>(
        "SELECT status_code, body FROM public.idempotency_requests WHERE company_id=$1 AND key=$2",
    )
    .bind(scope)
    .bind(&key)
    .fetch_optional(&pool)
    .await?;
    Ok(match answer {
        Some((Some(code), body)) => Claimed::Answered(
            u16::try_from(code).unwrap_or(StatusCode::OK.as_u16()),
            body.unwrap_or_default(),
        ),
        // No row: the holder gave the key back in between, and the client's next try gets it.
        Some((None, _)) | None => Claimed::InUse,
    })
}

/// A key held by the running request. Every way out but [`answer`](Self::answer) and
/// [`keep`](Self::keep) gives it back, also when the request's future is dropped.
struct Claim {
    pool: PgPool,
    scope: Uuid,
    key: String,
    /// Tells this claim from one that took the key over.
    id: Uuid,
    held: bool,
}

impl Claim {
    /// Store the response for later retries. When that fails the write has still happened, so the
    /// key stays claimed.
    async fn answer(mut self, status: StatusCode, body: Bytes) {
        self.held = false;
        let stored = sqlx::query(
            r"UPDATE public.idempotency_requests SET status_code = $4, body = $5
              WHERE company_id = $1 AND key = $2 AND claim = $3",
        )
        .bind(self.scope)
        .bind(&self.key)
        .bind(self.id)
        .bind(i32::from(status.as_u16()))
        .bind(std::str::from_utf8(&body).unwrap_or(""))
        .execute(&self.pool)
        .await;
        if let Err(error) = stored {
            tracing::error!(%error, "could not store the answer of an idempotent request");
        }
    }

    fn keep(mut self) {
        self.held = false;
    }

    async fn release(mut self) {
        self.held = false;
        give_back(&self.pool, self.scope, &self.key, self.id).await;
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        if !self.held {
            return;
        }
        // Without a runtime the process is ending, and the claim runs out by itself.
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let (pool, scope, id) = (self.pool.clone(), self.scope, self.id);
            let key = std::mem::take(&mut self.key);
            runtime.spawn(async move { give_back(&pool, scope, &key, id).await });
        }
    }
}

async fn give_back(pool: &PgPool, scope: Uuid, key: &str, id: Uuid) {
    let released = sqlx::query(
        "DELETE FROM public.idempotency_requests WHERE company_id=$1 AND key=$2 AND claim=$3",
    )
    .bind(scope)
    .bind(key)
    .bind(id)
    .execute(pool)
    .await;
    if let Err(error) = released {
        tracing::error!(%error, "could not give an idempotency key back; it runs out by itself");
    }
}
