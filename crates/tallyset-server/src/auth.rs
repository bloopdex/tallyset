//! Principals and credentials.
//!
//! - Users: Argon2id password hashes; dashboard sessions in a `__Host-` cookie with a CSRF token
//!   required on every state-changing request.
//! - API tokens (`tsp_…`): act as their user; for the CLI and automation.
//! - Consumer tokens (`tsc_…`): scoped to one application in one environment; distribution plane only.
//!
//! Tokens and session ids are 256 random bits, shown once, stored as SHA-256 hashes.

use crate::AppState;
use crate::error::{ApiError, ApiResult};
use argon2::Argon2;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use axum::extract::FromRequestParts;
use axum::http::Method;
use axum::http::request::Parts;
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};

pub const SESSION_COOKIE: &str = "__Host-tallyset_session";
pub const CSRF_HEADER: &str = "x-csrf-token";
pub const SESSION_HOURS: i64 = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    Viewer,
    Maintainer,
    Approver,
    Owner,
}

impl Role {
    pub fn parse(s: &str) -> Option<Role> {
        match s {
            "viewer" => Some(Role::Viewer),
            "maintainer" => Some(Role::Maintainer),
            "approver" => Some(Role::Approver),
            "owner" => Some(Role::Owner),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Viewer => "viewer",
            Role::Maintainer => "maintainer",
            Role::Approver => "approver",
            Role::Owner => "owner",
        }
    }
}

pub fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).expect("the OS random source is available");
    hex::encode(buf)
}

pub fn sha256_hex(s: &str) -> String {
    hex::encode(Sha256::digest(s.as_bytes()))
}

pub fn hash_password(password: &str) -> String {
    let mut salt = [0u8; 16];
    getrandom::fill(&mut salt).expect("the OS random source is available");
    Argon2::default().hash_password_with_salt(password.as_bytes(), &salt).expect("argon2 hashing").to_string()
}

pub fn verify_password(password: &str, hash: &str) -> bool {
    Argon2::default().verify_password(password.as_bytes(), hash).is_ok()
}

/// Minimum password policy: length only (NIST SP 800-63B favors length over composition rules).
pub fn check_password(password: &str) -> ApiResult<()> {
    if password.chars().count() < 12 {
        return Err(ApiError::invalid("passwords need at least 12 characters"));
    }
    if password.len() > 1024 {
        return Err(ApiError::invalid("passwords are limited to 1024 bytes"));
    }
    Ok(())
}

/// A new token: (plaintext shown once, stored hash, display prefix).
pub fn new_token(kind: &str) -> (String, String, String) {
    let prefix = if kind == "consumer" { "tsc_" } else { "tsp_" };
    let token = format!("{prefix}{}", random_hex(32));
    let hash = sha256_hex(&token);
    let display = token[..12].to_string();
    (token, hash, display)
}

/// An authenticated person (via session or API token).
#[derive(Debug, Clone)]
pub struct User {
    pub id: i64,
    pub username: String,
    pub is_admin: bool,
    pub via_session: bool,
    /// Expiry of the API token that authenticated this request, if it has one.
    pub token_expires_at: Option<String>,
    /// The API token that authenticated this request, if one did.
    pub token_id: Option<i64>,
}

impl User {
    pub fn actor(&self) -> String {
        format!("user:{}", self.username)
    }

    /// The user's role in a project, `None` if they have no access.
    pub fn role(&self, c: &Connection, project_id: i64) -> rusqlite::Result<Option<Role>> {
        if self.is_admin {
            return Ok(Some(Role::Owner));
        }
        let r: Option<String> = c
            .query_row("SELECT role FROM memberships WHERE user_id = ?1 AND project_id = ?2", params![self.id, project_id], |r| r.get(0))
            .optional()?;
        Ok(r.as_deref().and_then(Role::parse))
    }

    /// Require at least `min` in the project. No access at all reads as "not found", so project
    /// names do not leak across projects.
    pub fn require(&self, c: &Connection, project_id: i64, min: Role) -> ApiResult<Role> {
        match self.role(c, project_id)? {
            None => Err(ApiError::not_found("project")),
            Some(r) if r < min => Err(ApiError::forbidden(format!("this needs the {} role", min.as_str()))),
            Some(r) => Ok(r),
        }
    }

    pub fn require_admin(&self) -> ApiResult<()> {
        if self.is_admin { Ok(()) } else { Err(ApiError::forbidden("this needs an administrator")) }
    }
}

/// An authenticated consumer token.
#[derive(Debug, Clone)]
pub struct Consumer {
    pub token_id: i64,
    pub application_id: i64,
    pub environment_id: i64,
}

fn bearer(parts: &Parts) -> Option<&str> {
    parts.headers.get("authorization")?.to_str().ok()?.strip_prefix("Bearer ").map(str::trim)
}

pub fn cookie<'a>(parts: &'a Parts, name: &str) -> Option<&'a str> {
    parts
        .headers
        .get_all("cookie")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|kv| kv.trim().strip_prefix(name)?.strip_prefix('='))
}

/// Look up an unexpired, unrevoked token of `kind` by its plaintext; records its use.
type TokenRow = (i64, Option<i64>, Option<i64>, Option<i64>, Option<String>);

fn token_row(c: &Connection, kind: &str, token: &str) -> rusqlite::Result<Option<TokenRow>> {
    let now = crate::db::now();
    let row = c
        .query_row(
            "SELECT id, user_id, application_id, environment_id, expires_at FROM tokens
             WHERE hash = ?1 AND kind = ?2 AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at > ?3)",
            params![sha256_hex(token), kind, now],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?;
    if let Some((id, ..)) = row {
        // At most once a minute: a write per request would cost a disk sync per request.
        c.execute(
            "UPDATE tokens SET last_used_at = ?1 WHERE id = ?2 AND (last_used_at IS NULL OR last_used_at < ?3)",
            params![now, id, crate::db::ago(std::time::Duration::from_secs(60))],
        )?;
    }
    Ok(row)
}

fn active_user(c: &Connection, id: i64, via_session: bool) -> rusqlite::Result<Option<User>> {
    c.query_row("SELECT id, username, is_admin FROM users WHERE id = ?1 AND disabled = 0", [id], |r| {
        Ok(User { id: r.get(0)?, username: r.get(1)?, is_admin: r.get(2)?, via_session, token_expires_at: None, token_id: None })
    })
    .optional()
}

impl FromRequestParts<AppState> for User {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> ApiResult<User> {
        if let Some(token) = bearer(parts).map(str::to_owned) {
            if !token.starts_with("tsp_") {
                return Err(ApiError::unauthorized());
            }
            return state
                .db
                .call(move |c| -> ApiResult<User> {
                    let (token_id, user_id, _, _, expires_at) = token_row(c, "api", &token)?.ok_or_else(ApiError::unauthorized)?;
                    let user = active_user(c, user_id.unwrap_or_default(), false)?.ok_or_else(ApiError::unauthorized)?;
                    Ok(User { token_expires_at: expires_at, token_id: Some(token_id), ..user })
                })
                .await;
        }
        let session = cookie(parts, SESSION_COOKIE).ok_or_else(ApiError::unauthorized)?.to_owned();
        let csrf = parts.headers.get(CSRF_HEADER).and_then(|v| v.to_str().ok()).map(str::to_owned);
        let mutating = !matches!(parts.method, Method::GET | Method::HEAD | Method::OPTIONS);
        state
            .db
            .call(move |c| -> ApiResult<User> {
                let (user_id, expected): (i64, String) = c
                    .query_row(
                        "SELECT user_id, csrf FROM sessions WHERE id_hash = ?1 AND expires_at > ?2",
                        params![sha256_hex(&session), crate::db::now()],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?
                    .ok_or_else(ApiError::unauthorized)?;
                if mutating && csrf.as_deref().is_none_or(|t| !constant_eq(t, &expected)) {
                    return Err(ApiError::forbidden("missing or wrong CSRF token"));
                }
                active_user(c, user_id, true)?.ok_or_else(ApiError::unauthorized)
            })
            .await
    }
}

impl FromRequestParts<AppState> for Consumer {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> ApiResult<Consumer> {
        let token = bearer(parts).ok_or_else(ApiError::unauthorized)?.to_owned();
        if !token.starts_with("tsc_") {
            return Err(ApiError::unauthorized());
        }
        state
            .db
            .call(move |c| -> ApiResult<Consumer> {
                let (id, _, app, env, _) = token_row(c, "consumer", &token)?.ok_or_else(ApiError::unauthorized)?;
                Ok(Consumer {
                    token_id: id,
                    application_id: app.ok_or_else(ApiError::unauthorized)?,
                    environment_id: env.ok_or_else(ApiError::unauthorized)?,
                })
            })
            .await
    }
}

pub fn constant_eq(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Run CPU-heavy work (Argon2) on the blocking pool, never while holding the database lock.
/// At most two hashes per CPU at once (each takes about 19 MiB); a caller that waits more than five
/// seconds for a turn gets 429, so a burst of logins cannot exhaust memory.
pub async fn off_lock<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> ApiResult<T> {
    static SLOTS: std::sync::OnceLock<tokio::sync::Semaphore> = std::sync::OnceLock::new();
    let slots = SLOTS.get_or_init(|| tokio::sync::Semaphore::new(std::thread::available_parallelism().map_or(2, |n| n.get() * 2)));
    let Ok(Ok(_permit)) = tokio::time::timeout(std::time::Duration::from_secs(5), slots.acquire()).await else {
        return Err(ApiError::too_many());
    };
    Ok(tokio::task::spawn_blocking(f).await.expect("hashing task panicked"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passwords_and_tokens() {
        let h = hash_password("correct horse battery");
        assert!(h.starts_with("$argon2id$"));
        assert!(verify_password("correct horse battery", &h));
        assert!(!verify_password("wrong", &h));
        assert!(!verify_password("x", "not a hash"));
        // Made by argon2 0.5 (Tallyset 1.x): stored hashes must keep verifying after upgrades.
        let old = "$argon2id$v=19$m=19456,t=2,p=1$BwcHBwcHBwcHBwcHBwcHBw$WLRGUa13/B3MXznFse33FId4O++DaYL6ulYUMEhpRqE";
        assert!(verify_password("correct horse battery", old));
        assert!(!verify_password("correct horse batterz", old));
        let (t, hash, prefix) = new_token("consumer");
        assert!(t.starts_with("tsc_") && t.len() == 68);
        assert_eq!(hash, sha256_hex(&t));
        assert!(t.starts_with(&prefix));
        assert!(check_password("short").is_err());
        assert!(constant_eq("abc", "abc") && !constant_eq("abc", "abd") && !constant_eq("a", "ab"));
    }
}
