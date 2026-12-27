//! Control plane: `/api/v1`.

use crate::AppState;
use crate::auth::{self, Role, User};
use crate::db::now;
use crate::error::{ApiError, ApiResult};
use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::time::Duration;
use tallyset_core::adoption::AdoptionState;
use tallyset_core::document::{self, Document, Format};
use tallyset_core::schema::Schema;
use tallyset_core::{compat, diff};

pub fn router() -> Router<AppState> {
    let app = "/projects/{p}/apps/{a}";
    let env = "/projects/{p}/apps/{a}/envs/{e}";
    Router::new()
        .route("/session", post(login).get(session).delete(logout))
        .route("/session/password", post(change_password))
        .route("/tokens", get(list_api_tokens).post(create_api_token))
        .route("/tokens/{id}", delete(revoke_api_token))
        .route("/users", get(list_users).post(create_user))
        .route("/users/{username}", axum::routing::patch(update_user))
        .route("/server", get(server_info))
        .route("/overview", get(overview))
        .route("/audit", get(audit_all))
        .route("/projects", get(list_projects).post(create_project))
        .route("/projects/{p}", get(get_project))
        .route("/projects/{p}/members", get(list_members))
        .route("/projects/{p}/members/{username}", put(set_member).delete(remove_member))
        .route("/projects/{p}/envs", post(create_env))
        .route("/projects/{p}/envs/{e}", axum::routing::patch(update_env))
        .route("/projects/{p}/apps", post(create_app))
        .route("/projects/{p}/audit", get(audit_project))
        .route("/projects/{p}/consumer-tokens/{id}", delete(revoke_consumer_token))
        .route(app, get(get_app))
        .route(&format!("{app}/schemas"), get(list_schemas).post(push_schema))
        .route(&format!("{app}/schemas/{{n}}"), get(get_schema))
        .route(&format!("{app}/schemas/check"), post(check_schema))
        .route(&format!("{env}/promote"), get(preview_promotion).post(promote))
        .route(&format!("{app}/validate"), post(validate))
        .route(&format!("{app}/diff"), get(diff_envs))
        .route(&format!("{env}/versions"), get(list_versions).post(publish))
        .route(&format!("{env}/versions/{{seq}}"), get(get_version))
        .route(&format!("{env}/rollback"), post(rollback))
        .route(&format!("{env}/diff"), get(diff_versions))
        .route(&format!("{env}/consumers"), get(list_consumers))
        .route(&format!("{env}/consumers/{{id}}"), get(get_consumer))
        .route(&format!("{env}/tokens"), get(list_consumer_tokens).post(create_consumer_token))
}

// ---------- helpers ----------

pub fn check_slug(s: &str) -> ApiResult<()> {
    let ok = !s.is_empty()
        && s.len() <= 63
        && s.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if ok { Ok(()) } else { Err(ApiError::invalid(format!("`{s}` is not a valid slug (a-z, 0-9, '-', up to 63 characters)"))) }
}

pub(crate) fn check_text(field: &str, s: &str, max: usize) -> ApiResult<()> {
    if s.trim().is_empty() || s.len() > max || s.chars().any(|c| c.is_control() && c != '\n') {
        return Err(ApiError::invalid(format!("`{field}` must be 1..{max} bytes of text")));
    }
    Ok(())
}

pub fn audit(c: &Connection, actor: &str, action: &str, project: Option<i64>, target: &str, details: Value) -> rusqlite::Result<()> {
    c.execute(
        "INSERT INTO audit_events (at, actor, action, project_id, target, details) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![now(), actor, action, project, target, details.to_string()],
    )?;
    Ok(())
}

fn project_id(c: &Connection, slug: &str) -> ApiResult<i64> {
    c.query_row("SELECT id FROM projects WHERE slug = ?1", [slug], |r| r.get(0)).optional()?.ok_or_else(|| ApiError::not_found("project"))
}

/// Resolve the project and check the user's role there.
fn project_as(c: &Connection, user: &User, slug: &str, min: Role) -> ApiResult<(i64, Role)> {
    let id = project_id(c, slug)?;
    let role = user.require(c, id, min)?;
    Ok((id, role))
}

fn app_id(c: &Connection, project: i64, slug: &str) -> ApiResult<i64> {
    c.query_row("SELECT id FROM applications WHERE project_id = ?1 AND slug = ?2", params![project, slug], |r| r.get(0))
        .optional()?
        .ok_or_else(|| ApiError::not_found("application"))
}

/// (environment id, protected)
fn env_id(c: &Connection, project: i64, slug: &str) -> ApiResult<(i64, bool)> {
    c.query_row("SELECT id, protected FROM environments WHERE project_id = ?1 AND slug = ?2", params![project, slug], |r| {
        Ok((r.get(0)?, r.get(1)?))
    })
    .optional()?
    .ok_or_else(|| ApiError::not_found("environment"))
}

pub(crate) struct Scope {
    pub project: i64,
    pub app: i64,
    pub env: i64,
    pub protected: bool,
    pub role: Role,
}

pub(crate) fn scope(c: &Connection, user: &User, p: &str, a: &str, e: &str, min: Role) -> ApiResult<Scope> {
    let (project, role) = project_as(c, user, p, min)?;
    let app = app_id(c, project, a)?;
    let (env, protected) = env_id(c, project, e)?;
    Ok(Scope { project, app, env, protected, role })
}

/// Publishing to a protected environment needs the approver role.
pub(crate) fn require_publish(s: &Scope) -> ApiResult<()> {
    let min = if s.protected { Role::Approver } else { Role::Maintainer };
    if s.role < min {
        return Err(ApiError::forbidden(format!("publishing here needs the {} role", min.as_str())));
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct Head {
    pub id: i64,
    pub seq: i64,
    pub hash: String,
    pub schema_version_id: i64,
}

pub fn head(c: &Connection, app: i64, env: i64) -> rusqlite::Result<Option<Head>> {
    c.query_row(
        "SELECT v.id, v.seq, v.content_hash, v.schema_version_id FROM heads h JOIN versions v ON v.id = h.version_id
         WHERE h.application_id = ?1 AND h.environment_id = ?2",
        params![app, env],
        |r| Ok(Head { id: r.get(0)?, seq: r.get(1)?, hash: r.get(2)?, schema_version_id: r.get(3)? }),
    )
    .optional()
}

/// (schema row id, version number, compiled)
pub(crate) fn load_schema(c: &Connection, app: i64, version: Option<i64>) -> ApiResult<(i64, i64, Schema)> {
    let row: Option<(i64, i64, String)> = match version {
        Some(n) => c
            .query_row("SELECT id, version, body FROM schema_versions WHERE application_id = ?1 AND version = ?2", params![app, n], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .optional()?,
        None => c
            .query_row(
                "SELECT id, version, body FROM schema_versions WHERE application_id = ?1 ORDER BY version DESC LIMIT 1",
                [app],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?,
    };
    let (id, n, body) = row.ok_or_else(|| match version {
        Some(n) => ApiError::not_found(&format!("schema version {n}")),
        None => ApiError::conflict("no_schema", "the application has no schema yet; push one first (`tallyset schema push`)"),
    })?;
    let raw: Value = serde_json::from_str(&body).map_err(|_| ApiError::invalid("stored schema is not JSON"))?;
    let compiled = Schema::compile(&raw).map_err(|e| ApiError::invalid(e.to_string()))?;
    Ok((id, n, compiled))
}

pub(crate) fn schema_by_row(c: &Connection, id: i64) -> ApiResult<(i64, Schema)> {
    let (n, body): (i64, String) =
        c.query_row("SELECT version, body FROM schema_versions WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))?;
    let raw: Value = serde_json::from_str(&body).map_err(|_| ApiError::invalid("stored schema is not JSON"))?;
    Ok((n, Schema::compile(&raw).map_err(|e| ApiError::invalid(e.to_string()))?))
}

#[derive(Deserialize)]
pub(crate) struct DocInput {
    content: String,
    #[serde(default)]
    format: Option<String>,
}

pub(crate) fn parse_input(i: &DocInput) -> ApiResult<Document> {
    let format = match i.format.as_deref() {
        None => Format::Json,
        Some(f) => Format::parse(f).ok_or_else(|| ApiError::invalid("`format` must be json, yaml or toml"))?,
    };
    document::parse(i.content.as_bytes(), format).map_err(|e| ApiError::invalid(e.to_string()))
}

pub(crate) fn version_json(c: &Connection, id: i64, with_document: bool) -> ApiResult<Value> {
    let v = c.query_row(
        "SELECT v.id, v.seq, v.content_hash, s.version, p.seq, rb.seq, pf.id, v.author, v.message, v.warnings, v.created_at, v.content,
                (SELECT version_id FROM heads h WHERE h.application_id = v.application_id AND h.environment_id = v.environment_id) = v.id,
                pe.slug, pf.seq
         FROM versions v
         JOIN schema_versions s ON s.id = v.schema_version_id
         LEFT JOIN versions p ON p.id = v.parent_id
         LEFT JOIN versions rb ON rb.id = v.rollback_of
         LEFT JOIN versions pf ON pf.id = v.promoted_from
         LEFT JOIN environments pe ON pe.id = pf.environment_id
         WHERE v.id = ?1",
        [id],
        |r| {
            let warnings: String = r.get(9)?;
            let content: String = r.get(11)?;
            let mut j = json!({
                "id": r.get::<_, i64>(0)?,
                "seq": r.get::<_, i64>(1)?,
                "content_hash": r.get::<_, String>(2)?,
                "schema_version": r.get::<_, i64>(3)?,
                "parent_seq": r.get::<_, Option<i64>>(4)?,
                "rollback_of_seq": r.get::<_, Option<i64>>(5)?,
                "author": r.get::<_, String>(7)?,
                "message": r.get::<_, String>(8)?,
                "warnings": serde_json::from_str::<Value>(&warnings).unwrap_or(json!([])),
                "created_at": r.get::<_, String>(10)?,
                "is_head": r.get::<_, Option<bool>>(12)?.unwrap_or(false),
            });
            if r.get::<_, Option<i64>>(6)?.is_some() {
                j["promoted_from"] = json!({"environment": r.get::<_, String>(13)?, "seq": r.get::<_, i64>(14)?});
            }
            if with_document {
                j["document"] = serde_json::from_str(&content).unwrap_or(Value::Null);
            }
            Ok(j)
        },
    )?;
    Ok(v)
}

// ---------- session & users ----------

#[derive(Deserialize)]
struct LoginBody {
    username: String,
    password: String,
}

fn session_cookie(value: &str, max_age: i64) -> HeaderValue {
    HeaderValue::from_str(&format!("{}={value}; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age={max_age}", auth::SESSION_COOKIE))
        .expect("cookie header")
}

async fn login(State(st): State<AppState>, ConnectInfo(addr): ConnectInfo<SocketAddr>, Json(b): Json<LoginBody>) -> ApiResult<Response> {
    let wrong = || ApiError::new(StatusCode::UNAUTHORIZED, "unauthorized", "wrong username or password");
    // Per address, and per address and user: guessing one password or spraying many users.
    let ip = crate::limits::client_key(addr.ip());
    if !st.limiter.allow(&format!("login:{ip}"), 100, Duration::from_secs(300))
        || !st.limiter.allow(&format!("login:{ip}:{}", b.username.chars().take(64).collect::<String>()), 10, Duration::from_secs(300))
    {
        return Err(ApiError::too_many());
    }
    // Usernames are slugs: anything else cannot exist, and is neither looked up nor recorded.
    if check_slug(&b.username).is_err() {
        return Err(wrong());
    }
    let username = b.username.clone();
    let row: Option<(i64, String, bool)> = st
        .db
        .call(move |c| {
            c.query_row("SELECT id, password_hash, is_admin FROM users WHERE username = ?1 AND disabled = 0", [&username], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .optional()
        })
        .await?;
    let hash = row.as_ref().map(|r| r.1.clone());
    let password = b.password;
    let ok = auth::off_lock(move || {
        // Verify against a dummy hash when the user does not exist, so timing does not reveal usernames.
        static DUMMY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        let dummy = DUMMY.get_or_init(|| auth::hash_password("timing-equaliser-not-a-password"));
        auth::verify_password(&password, hash.as_deref().unwrap_or(dummy))
    })
    .await?;
    let res = st
        .db
        .write(move |c| -> ApiResult<Option<(String, Value)>> {
            let known = row.is_some();
            // The user may have been disabled while the password was checked.
            let active = |id: i64| c.query_row("SELECT NOT disabled FROM users WHERE id = ?1", [id], |r| r.get::<_, bool>(0));
            let Some((id, _, is_admin)) = row.filter(|r| ok && active(r.0).unwrap_or(false)) else {
                // Unknown names are not recorded: people type passwords into the username field.
                let actor = if known { format!("user:{}", b.username) } else { "unknown-user".to_owned() };
                audit(c, &actor, "session.login_failed", None, "session", json!({}))?;
                return Ok(None);
            };
            let sid = auth::random_hex(32);
            let csrf = auth::random_hex(32);
            let expires = jiff::Timestamp::now() + jiff::SignedDuration::from_hours(auth::SESSION_HOURS);
            c.execute("DELETE FROM sessions WHERE expires_at <= ?1", [now()])?;
            c.execute(
                "INSERT INTO sessions (id_hash, user_id, csrf, created_at, expires_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![auth::sha256_hex(&sid), id, csrf, now(), crate::db::ts(expires)],
            )?;
            audit(c, &format!("user:{}", b.username), "session.login", None, "session", json!({}))?;
            Ok(Some((sid, json!({"user": {"username": b.username, "is_admin": is_admin}, "csrf": csrf}))))
        })
        .await?
        // Committed above, so the failed attempt stays in the audit log.
        .ok_or_else(wrong)?;
    let mut resp = Json(res.1).into_response();
    resp.headers_mut().insert(header::SET_COOKIE, session_cookie(&res.0, auth::SESSION_HOURS * 3600));
    Ok(resp)
}

async fn session(State(st): State<AppState>, user: User, headers: HeaderMap) -> ApiResult<Json<Value>> {
    let sid = headers
        .get_all("cookie")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|kv| kv.trim().strip_prefix(auth::SESSION_COOKIE)?.strip_prefix('=').map(str::to_owned));
    let csrf = match (user.via_session, sid) {
        (true, Some(sid)) => {
            st.db
                .call(move |c| {
                    c.query_row("SELECT csrf FROM sessions WHERE id_hash = ?1", [auth::sha256_hex(&sid)], |r| r.get::<_, String>(0))
                        .optional()
                })
                .await?
        }
        _ => None,
    };
    Ok(Json(json!({"user": {"username": user.username, "is_admin": user.is_admin}, "csrf": csrf})))
}

async fn logout(State(st): State<AppState>, user: User, headers: HeaderMap) -> ApiResult<Response> {
    let sid = headers
        .get_all("cookie")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|kv| kv.trim().strip_prefix(auth::SESSION_COOKIE)?.strip_prefix('=').map(str::to_owned));
    st.db
        .write(move |c| -> ApiResult<()> {
            if let Some(sid) = sid {
                c.execute("DELETE FROM sessions WHERE id_hash = ?1", [auth::sha256_hex(&sid)])?;
            }
            audit(c, &user.actor(), "session.logout", None, "session", json!({}))?;
            Ok(())
        })
        .await?;
    let mut resp = StatusCode::NO_CONTENT.into_response();
    resp.headers_mut().insert(header::SET_COOKIE, session_cookie("", 0));
    Ok(resp)
}

#[derive(Deserialize)]
struct PasswordBody {
    current: String,
    new: String,
}

async fn change_password(State(st): State<AppState>, user: User, Json(b): Json<PasswordBody>) -> ApiResult<StatusCode> {
    auth::check_password(&b.new)?;
    let id = user.id;
    let old: String = st.db.call(move |c| c.query_row("SELECT password_hash FROM users WHERE id = ?1", [id], |r| r.get(0))).await?;
    let (ok, new, check) = (b.current, b.new, old.clone());
    let (ok, new) = auth::off_lock(move || (auth::verify_password(&ok, &check), auth::hash_password(&new))).await?;
    if !ok {
        return Err(ApiError::forbidden("the current password is wrong"));
    }
    st.db
        .write(move |c| -> ApiResult<()> {
            // Only if nobody changed it meanwhile.
            if c.execute("UPDATE users SET password_hash = ?1 WHERE id = ?2 AND password_hash = ?3", params![new, user.id, old])? == 0 {
                return Err(ApiError::conflict("changed", "the password was changed meanwhile; sign in again"));
            }
            // Every other session of this user ends.
            c.execute("DELETE FROM sessions WHERE user_id = ?1", [user.id])?;
            audit(c, &user.actor(), "user.password_changed", None, &format!("user:{}", user.username), json!({}))?;
            Ok(())
        })
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct NewUser {
    username: String,
    password: String,
    #[serde(default)]
    is_admin: bool,
}

async fn create_user(State(st): State<AppState>, user: User, Json(b): Json<NewUser>) -> ApiResult<(StatusCode, Json<Value>)> {
    user.require_admin()?;
    check_slug(&b.username)?;
    auth::check_password(&b.password)?;
    let password = b.password.clone();
    let hash = auth::off_lock(move || auth::hash_password(&password)).await?;
    st.db
        .write(move |c| -> ApiResult<()> {
            let exists: bool = c.query_row("SELECT EXISTS(SELECT 1 FROM users WHERE username = ?1)", [&b.username], |r| r.get(0))?;
            if exists {
                return Err(ApiError::conflict("exists", "a user with that name exists"));
            }
            c.execute(
                "INSERT INTO users (username, password_hash, is_admin, created_at) VALUES (?1, ?2, ?3, ?4)",
                params![b.username, hash, b.is_admin, now()],
            )?;
            audit(c, &user.actor(), "user.created", None, &format!("user:{}", b.username), json!({"is_admin": b.is_admin}))?;
            Ok(())
        })
        .await?;
    Ok((StatusCode::CREATED, Json(json!({"created": true}))))
}

async fn list_users(State(st): State<AppState>, user: User) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    let users = st
        .db
        .call(|c| -> rusqlite::Result<Vec<Value>> {
            let mut s = c.prepare("SELECT username, is_admin, disabled, created_at FROM users ORDER BY username")?;
            s.query_map([], |r| {
                Ok(json!({"username": r.get::<_, String>(0)?, "is_admin": r.get::<_, bool>(1)?, "disabled": r.get::<_, bool>(2)?, "created_at": r.get::<_, String>(3)?}))
            })?
            .collect()
        })
        .await?;
    Ok(Json(json!({ "users": users })))
}

#[derive(Deserialize)]
struct UserPatch {
    disabled: Option<bool>,
    is_admin: Option<bool>,
    password: Option<String>,
}

async fn update_user(
    State(st): State<AppState>,
    user: User,
    Path(username): Path<String>,
    Json(b): Json<UserPatch>,
) -> ApiResult<StatusCode> {
    user.require_admin()?;
    if let Some(p) = &b.password {
        auth::check_password(p)?;
    }
    if username == user.username && (b.disabled == Some(true) || b.is_admin == Some(false)) {
        return Err(ApiError::conflict("self_lockout", "administrators cannot disable or demote themselves"));
    }
    let new_hash = match b.password.clone() {
        Some(p) => Some(auth::off_lock(move || auth::hash_password(&p)).await?),
        None => None,
    };
    st.db
        .write(move |c| -> ApiResult<()> {
            let id: i64 = c
                .query_row("SELECT id FROM users WHERE username = ?1", [&username], |r| r.get(0))
                .optional()?
                .ok_or_else(|| ApiError::not_found("user"))?;
            if let Some(d) = b.disabled {
                c.execute("UPDATE users SET disabled = ?1 WHERE id = ?2", params![d, id])?;
                if d {
                    c.execute("DELETE FROM sessions WHERE user_id = ?1", [id])?;
                    c.execute("UPDATE tokens SET revoked_at = ?1 WHERE user_id = ?2 AND revoked_at IS NULL", params![now(), id])?;
                }
            }
            if let Some(a) = b.is_admin {
                c.execute("UPDATE users SET is_admin = ?1 WHERE id = ?2", params![a, id])?;
            }
            if let Some(h) = &new_hash {
                // A reset is a recovery: whatever the old password let someone create goes too.
                c.execute("UPDATE users SET password_hash = ?1 WHERE id = ?2", params![h, id])?;
                c.execute("DELETE FROM sessions WHERE user_id = ?1", [id])?;
                c.execute("UPDATE tokens SET revoked_at = ?1 WHERE user_id = ?2 AND revoked_at IS NULL", params![now(), id])?;
            }
            audit(
                c,
                &user.actor(),
                "user.updated",
                None,
                &format!("user:{username}"),
                json!({"disabled": b.disabled, "is_admin": b.is_admin, "password_reset": b.password.is_some()}),
            )?;
            Ok(())
        })
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---------- API tokens ----------

#[derive(Deserialize)]
struct NewToken {
    name: String,
    expires_in_days: Option<i64>,
}

/// Expiry of a new token: as asked, but never later than the API token that creates it.
fn expiry(user: &User, days: Option<i64>) -> ApiResult<Option<String>> {
    let asked = match days {
        None => None,
        Some(d) if (1..=3650).contains(&d) => Some(jiff::Timestamp::now() + jiff::SignedDuration::from_hours(24 * d)),
        Some(_) => return Err(ApiError::invalid("`expires_in_days` must be 1..3650")),
    };
    let parent = user.token_expires_at.as_deref().and_then(|p| p.parse::<jiff::Timestamp>().ok());
    Ok(match (asked, parent) {
        (Some(a), Some(p)) => Some(a.min(p)),
        (a, p) => a.or(p),
    }
    .map(crate::db::ts))
}

fn token_rows(c: &Connection, sql: &str, p: impl rusqlite::Params) -> rusqlite::Result<Vec<Value>> {
    let mut s = c.prepare(sql)?;
    s.query_map(p, |r| {
        Ok(json!({
            "id": r.get::<_, i64>(0)?, "name": r.get::<_, String>(1)?, "prefix": r.get::<_, String>(2)?,
            "created_by": r.get::<_, String>(3)?, "created_at": r.get::<_, String>(4)?, "expires_at": r.get::<_, Option<String>>(5)?,
            "revoked_at": r.get::<_, Option<String>>(6)?, "last_used_at": r.get::<_, Option<String>>(7)?,
        }))
    })?
    .collect()
}

const TOKEN_COLS: &str = "id, name, prefix, created_by, created_at, expires_at, revoked_at, last_used_at";

async fn list_api_tokens(State(st): State<AppState>, user: User) -> ApiResult<Json<Value>> {
    let rows = st
        .db
        .call(move |c| {
            token_rows(c, &format!("SELECT {TOKEN_COLS} FROM tokens WHERE kind = 'api' AND user_id = ?1 ORDER BY id"), [user.id])
        })
        .await?;
    Ok(Json(json!({ "tokens": rows })))
}

async fn create_api_token(State(st): State<AppState>, user: User, Json(b): Json<NewToken>) -> ApiResult<(StatusCode, Json<Value>)> {
    check_text("name", &b.name, 100)?;
    let expires = expiry(&user, b.expires_in_days)?;
    let (token, hash, prefix) = auth::new_token("api");
    let id = st
        .db
        .write(move |c| -> ApiResult<i64> {
            c.execute(
                "INSERT INTO tokens (kind, name, hash, prefix, user_id, created_by, created_at, expires_at, parent_id)
                 VALUES ('api', ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![b.name, hash, prefix, user.id, user.actor(), now(), expires, user.token_id],
            )?;
            let id = c.last_insert_rowid();
            audit(c, &user.actor(), "token.created", None, &format!("api-token:{id}"), json!({"name": b.name, "expires_at": expires}))?;
            Ok(id)
        })
        .await?;
    Ok((StatusCode::CREATED, Json(json!({"id": id, "token": token}))))
}

async fn revoke_api_token(State(st): State<AppState>, user: User, Path(id): Path<i64>) -> ApiResult<StatusCode> {
    st.db
        .write(move |c| -> ApiResult<()> {
            let owner: i64 = c
                .query_row("SELECT user_id FROM tokens WHERE id = ?1 AND kind = 'api'", [id], |r| r.get(0))
                .optional()?
                .ok_or_else(|| ApiError::not_found("token"))?;
            if owner != user.id && !user.is_admin {
                return Err(ApiError::not_found("token"));
            }
            // With every token it made, and theirs: a leaked token's successors go with it.
            c.execute(
                "WITH RECURSIVE made(id) AS (SELECT ?2 UNION SELECT t.id FROM tokens t JOIN made ON t.parent_id = made.id)
                 UPDATE tokens SET revoked_at = COALESCE(revoked_at, ?1) WHERE id IN (SELECT id FROM made)",
                params![now(), id],
            )?;
            audit(c, &user.actor(), "token.revoked", None, &format!("api-token:{id}"), json!({}))?;
            Ok(())
        })
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---------- projects, members, environments, applications ----------

#[derive(Deserialize)]
struct NewProject {
    slug: String,
    name: Option<String>,
    environments: Option<Vec<String>>,
}

pub const DEFAULT_ENVIRONMENTS: [&str; 4] = ["development", "testing", "staging", "production"];

async fn create_project(State(st): State<AppState>, user: User, Json(b): Json<NewProject>) -> ApiResult<(StatusCode, Json<Value>)> {
    user.require_admin()?;
    check_slug(&b.slug)?;
    let name = b.name.clone().unwrap_or_else(|| b.slug.clone());
    check_text("name", &name, 100)?;
    let envs: Vec<String> = b.environments.clone().unwrap_or_else(|| DEFAULT_ENVIRONMENTS.iter().map(|s| s.to_string()).collect());
    for e in &envs {
        check_slug(e)?;
    }
    st.db
        .write(move |c| -> ApiResult<()> {
            if c.query_row("SELECT EXISTS(SELECT 1 FROM projects WHERE slug = ?1)", [&b.slug], |r| r.get::<_, bool>(0))? {
                return Err(ApiError::conflict("exists", "a project with that slug exists"));
            }
            c.execute("INSERT INTO projects (slug, name, created_at) VALUES (?1, ?2, ?3)", params![b.slug, name, now()])?;
            let pid = c.last_insert_rowid();
            for (i, e) in envs.iter().enumerate() {
                c.execute(
                    "INSERT INTO environments (project_id, slug, name, position, protected, created_at) VALUES (?1, ?2, ?2, ?3, ?4, ?5)",
                    params![pid, e, i as i64, e == "production", now()],
                )?;
            }
            audit(c, &user.actor(), "project.created", Some(pid), &format!("project:{}", b.slug), json!({"environments": envs}))?;
            Ok(())
        })
        .await?;
    Ok((StatusCode::CREATED, Json(json!({"created": true}))))
}

async fn list_projects(State(st): State<AppState>, user: User) -> ApiResult<Json<Value>> {
    let rows = st
        .db
        .call(move |c| -> rusqlite::Result<Vec<Value>> {
            let mut s = c.prepare(
                "SELECT p.slug, p.name, p.created_at, m.role FROM projects p LEFT JOIN memberships m ON m.project_id = p.id AND m.user_id = ?1
                 WHERE ?2 OR m.role IS NOT NULL ORDER BY p.slug",
            )?;
            s.query_map(params![user.id, user.is_admin], |r| {
                let role: Option<String> = r.get(3)?;
                Ok(json!({"slug": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)?, "created_at": r.get::<_, String>(2)?,
                          "role": if user.is_admin { "owner".to_string() } else { role.unwrap_or_default() }}))
            })?
            .collect()
        })
        .await?;
    Ok(Json(json!({ "projects": rows })))
}

async fn get_project(State(st): State<AppState>, user: User, Path(p): Path<String>) -> ApiResult<Json<Value>> {
    let v = st
        .db
        .call(move |c| -> ApiResult<Value> {
            let (pid, role) = project_as(c, &user, &p, Role::Viewer)?;
            let name: String = c.query_row("SELECT name FROM projects WHERE id = ?1", [pid], |r| r.get(0))?;
            let mut s = c.prepare("SELECT slug, name, position, protected FROM environments WHERE project_id = ?1 ORDER BY position")?;
            let envs: Vec<Value> = s
                .query_map([pid], |r| {
                    Ok(json!({"slug": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)?, "position": r.get::<_, i64>(2)?, "protected": r.get::<_, bool>(3)?}))
                })?
                .collect::<rusqlite::Result<_>>()?;
            let mut s = c.prepare("SELECT slug, name, created_at FROM applications WHERE project_id = ?1 ORDER BY slug")?;
            let apps: Vec<Value> = s
                .query_map([pid], |r| Ok(json!({"slug": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)?, "created_at": r.get::<_, String>(2)?})))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(json!({"slug": p, "name": name, "role": role.as_str(), "environments": envs, "applications": apps}))
        })
        .await?;
    Ok(Json(v))
}

async fn list_members(State(st): State<AppState>, user: User, Path(p): Path<String>) -> ApiResult<Json<Value>> {
    let v = st
        .db
        .call(move |c| -> ApiResult<Value> {
            let (pid, _) = project_as(c, &user, &p, Role::Viewer)?;
            let mut s = c.prepare(
                "SELECT u.username, m.role FROM memberships m JOIN users u ON u.id = m.user_id WHERE m.project_id = ?1 ORDER BY u.username",
            )?;
            let rows: Vec<Value> = s
                .query_map([pid], |r| Ok(json!({"username": r.get::<_, String>(0)?, "role": r.get::<_, String>(1)?})))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(json!({ "members": rows }))
        })
        .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct MemberBody {
    role: String,
}

async fn set_member(
    State(st): State<AppState>,
    user: User,
    Path((p, username)): Path<(String, String)>,
    Json(b): Json<MemberBody>,
) -> ApiResult<StatusCode> {
    let role = Role::parse(&b.role).ok_or_else(|| ApiError::invalid("role must be viewer, maintainer, approver or owner"))?;
    st.db
        .write(move |c| -> ApiResult<()> {
            let (pid, _) = project_as(c, &user, &p, Role::Owner)?;
            let uid: i64 = c
                .query_row("SELECT id FROM users WHERE username = ?1", [&username], |r| r.get(0))
                .optional()?
                .ok_or_else(|| ApiError::not_found("user"))?;
            c.execute(
                "INSERT INTO memberships (user_id, project_id, role) VALUES (?1, ?2, ?3) ON CONFLICT (user_id, project_id) DO UPDATE SET role = excluded.role",
                params![uid, pid, role.as_str()],
            )?;
            audit(c, &user.actor(), "member.set", Some(pid), &format!("user:{username}"), json!({"role": role.as_str()}))?;
            Ok(())
        })
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn remove_member(State(st): State<AppState>, user: User, Path((p, username)): Path<(String, String)>) -> ApiResult<StatusCode> {
    st.db
        .write(move |c| -> ApiResult<()> {
            let (pid, _) = project_as(c, &user, &p, Role::Owner)?;
            let n = c.execute(
                "DELETE FROM memberships WHERE project_id = ?1 AND user_id = (SELECT id FROM users WHERE username = ?2)",
                params![pid, username],
            )?;
            if n == 0 {
                return Err(ApiError::not_found("member"));
            }
            audit(c, &user.actor(), "member.removed", Some(pid), &format!("user:{username}"), json!({}))?;
            Ok(())
        })
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct NewEnv {
    slug: String,
    name: Option<String>,
    #[serde(default)]
    protected: bool,
}

async fn create_env(State(st): State<AppState>, user: User, Path(p): Path<String>, Json(b): Json<NewEnv>) -> ApiResult<StatusCode> {
    check_slug(&b.slug)?;
    if let Some(name) = &b.name {
        check_text("name", name, 100)?;
    }
    st.db
        .write(move |c| -> ApiResult<()> {
            let (pid, _) = project_as(c, &user, &p, Role::Owner)?;
            if c.query_row("SELECT EXISTS(SELECT 1 FROM environments WHERE project_id = ?1 AND slug = ?2)", params![pid, b.slug], |r| {
                r.get::<_, bool>(0)
            })? {
                return Err(ApiError::conflict("exists", "an environment with that slug exists"));
            }
            let pos: i64 =
                c.query_row("SELECT COALESCE(MAX(position) + 1, 0) FROM environments WHERE project_id = ?1", [pid], |r| r.get(0))?;
            c.execute(
                "INSERT INTO environments (project_id, slug, name, position, protected, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![pid, b.slug, b.name.clone().unwrap_or_else(|| b.slug.clone()), pos, b.protected, now()],
            )?;
            audit(
                c,
                &user.actor(),
                "environment.created",
                Some(pid),
                &format!("environment:{}", b.slug),
                json!({"protected": b.protected}),
            )?;
            Ok(())
        })
        .await?;
    Ok(StatusCode::CREATED)
}

#[derive(Deserialize)]
struct EnvPatch {
    protected: bool,
}

async fn update_env(
    State(st): State<AppState>,
    user: User,
    Path((p, e)): Path<(String, String)>,
    Json(b): Json<EnvPatch>,
) -> ApiResult<StatusCode> {
    st.db
        .write(move |c| -> ApiResult<()> {
            let (pid, _) = project_as(c, &user, &p, Role::Owner)?;
            let (eid, _) = env_id(c, pid, &e)?;
            c.execute("UPDATE environments SET protected = ?1 WHERE id = ?2", params![b.protected, eid])?;
            audit(c, &user.actor(), "environment.updated", Some(pid), &format!("environment:{e}"), json!({"protected": b.protected}))?;
            Ok(())
        })
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct NewApp {
    slug: String,
    name: Option<String>,
}

async fn create_app(State(st): State<AppState>, user: User, Path(p): Path<String>, Json(b): Json<NewApp>) -> ApiResult<StatusCode> {
    check_slug(&b.slug)?;
    if let Some(name) = &b.name {
        check_text("name", name, 100)?;
    }
    st.db
        .write(move |c| -> ApiResult<()> {
            let (pid, _) = project_as(c, &user, &p, Role::Maintainer)?;
            if c.query_row("SELECT EXISTS(SELECT 1 FROM applications WHERE project_id = ?1 AND slug = ?2)", params![pid, b.slug], |r| {
                r.get::<_, bool>(0)
            })? {
                return Err(ApiError::conflict("exists", "an application with that slug exists"));
            }
            c.execute(
                "INSERT INTO applications (project_id, slug, name, created_at) VALUES (?1, ?2, ?3, ?4)",
                params![pid, b.slug, b.name.clone().unwrap_or_else(|| b.slug.clone()), now()],
            )?;
            audit(c, &user.actor(), "application.created", Some(pid), &format!("application:{}", b.slug), json!({}))?;
            Ok(())
        })
        .await?;
    Ok(StatusCode::CREATED)
}

/// Adoption counts for the head version of every consumer in (app, env).
pub fn adoption_summary(c: &Connection, app: i64, env: i64, stale_after: Duration) -> rusqlite::Result<Value> {
    let h = head(c, app, env)?;
    let cutoff = crate::db::ago(stale_after);
    let mut s = c.prepare(
        "SELECT COALESCE(a.state, 'pending'), c.last_seen < ?3 FROM consumers c
         LEFT JOIN adoptions a ON a.consumer_id = c.id AND a.version_id = ?4
         WHERE c.application_id = ?1 AND c.environment_id = ?2",
    )?;
    let mut counts = serde_json::Map::new();
    for st in AdoptionState::ALL {
        counts.insert(st.as_str().into(), json!(0));
    }
    let (mut total, mut stale) = (0, 0);
    let rows = s.query_map(params![app, env, cutoff, h.as_ref().map(|h| h.id)], |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)))?;
    for row in rows {
        let (state, is_stale) = row?;
        total += 1;
        if is_stale {
            stale += 1;
            continue;
        }
        if h.is_some() {
            *counts.get_mut(&state).expect("known state") = json!(counts[&state].as_i64().unwrap_or(0) + 1);
        }
    }
    Ok(json!({"head_seq": h.map(|h| h.seq), "consumers": total, "stale": stale, "states": counts}))
}

async fn get_app(State(st): State<AppState>, user: User, Path((p, a)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    let stale = st.settings.stale_after;
    let v = st
        .db
        .call(move |c| -> ApiResult<Value> {
            let (pid, role) = project_as(c, &user, &p, Role::Viewer)?;
            let aid = app_id(c, pid, &a)?;
            let name: String = c.query_row("SELECT name FROM applications WHERE id = ?1", [aid], |r| r.get(0))?;
            let schema: Option<i64> =
                c.query_row("SELECT MAX(version) FROM schema_versions WHERE application_id = ?1", [aid], |r| r.get(0))?;
            let mut s = c.prepare("SELECT id, slug, protected FROM environments WHERE project_id = ?1 ORDER BY position")?;
            let envs: Vec<(i64, String, bool)> =
                s.query_map([pid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
            let mut out = Vec::new();
            for (eid, slug, protected) in envs {
                let head_v = match head(c, aid, eid)? {
                    Some(h) => Some(version_json(c, h.id, false)?),
                    None => None,
                };
                out.push(
                    json!({"environment": slug, "protected": protected, "head": head_v, "adoption": adoption_summary(c, aid, eid, stale)?}),
                );
            }
            Ok(json!({"slug": a, "name": name, "project": p, "role": role.as_str(), "latest_schema_version": schema, "environments": out}))
        })
        .await?;
    Ok(Json(v))
}

// ---------- schemas ----------

#[derive(Deserialize)]
struct SchemaBody {
    schema: Value,
    message: String,
}

async fn push_schema(
    State(st): State<AppState>,
    user: User,
    Path((p, a)): Path<(String, String)>,
    Json(b): Json<SchemaBody>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    check_text("message", &b.message, 2000)?;
    let schema = Schema::compile(&b.schema).map_err(|e| ApiError::invalid(e.to_string()))?;
    let canonical = serde_json::to_string(&b.schema).expect("Value serializes");
    let hash = document::content_hash(canonical.as_bytes());
    let v = st
        .db
        .write(move |c| -> ApiResult<Value> {
            let (pid, _) = project_as(c, &user, &p, Role::Maintainer)?;
            let aid = app_id(c, pid, &a)?;
            let latest = latest_schema_raw(c, aid)?;
            if let Some((n, raw)) = &latest
                && document::content_hash(serde_json::to_string(raw).expect("Value serializes").as_bytes()) == hash
            {
                return Err(ApiError::conflict("unchanged", format!("identical to schema version {n}")));
            }
            let impact = schema_impact(c, pid, aid, latest.as_ref().map(|l| &l.1), &b.schema, &schema)?;
            let n = latest.map_or(1, |l| l.0 + 1);
            c.execute(
                "INSERT INTO schema_versions (application_id, version, body, hash, author, message, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![aid, n, canonical, hash, user.actor(), b.message, now()],
            )?;
            audit(
                c,
                &user.actor(),
                "schema.pushed",
                Some(pid),
                &format!("application:{a}/schema:{n}"),
                json!({"hash": hash, "verdict": impact["verdict"]}),
            )?;
            Ok(json!({"version": n, "hash": hash, "impact": impact}))
        })
        .await?;
    Ok((StatusCode::CREATED, Json(v)))
}

async fn list_schemas(State(st): State<AppState>, user: User, Path((p, a)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    let v = st
        .db
        .call(move |c| -> ApiResult<Value> {
            let (pid, _) = project_as(c, &user, &p, Role::Viewer)?;
            let aid = app_id(c, pid, &a)?;
            let mut s = c.prepare("SELECT version, hash, author, message, created_at FROM schema_versions WHERE application_id = ?1 ORDER BY version DESC")?;
            let rows: Vec<Value> = s
                .query_map([aid], |r| {
                    Ok(json!({"version": r.get::<_, i64>(0)?, "hash": r.get::<_, String>(1)?, "author": r.get::<_, String>(2)?, "message": r.get::<_, String>(3)?, "created_at": r.get::<_, String>(4)?}))
                })?
                .collect::<rusqlite::Result<_>>()?;
            Ok(json!({ "schemas": rows }))
        })
        .await?;
    Ok(Json(v))
}

async fn get_schema(State(st): State<AppState>, user: User, Path((p, a, n)): Path<(String, String, i64)>) -> ApiResult<Json<Value>> {
    let v = st
        .db
        .call(move |c| -> ApiResult<Value> {
            let (pid, _) = project_as(c, &user, &p, Role::Viewer)?;
            let aid = app_id(c, pid, &a)?;
            c.query_row(
                "SELECT version, hash, author, message, created_at, body FROM schema_versions WHERE application_id = ?1 AND version = ?2",
                params![aid, n],
                |r| {
                    Ok(json!({"version": r.get::<_, i64>(0)?, "hash": r.get::<_, String>(1)?, "author": r.get::<_, String>(2)?, "message": r.get::<_, String>(3)?,
                              "created_at": r.get::<_, String>(4)?, "schema": serde_json::from_str::<Value>(&r.get::<_, String>(5)?).unwrap_or(Value::Null)}))
                },
            )
            .optional()?
            .ok_or_else(|| ApiError::not_found("schema version"))
            .and_then(|mut v| {
                let previous: Option<String> = c
                    .query_row("SELECT body FROM schema_versions WHERE application_id = ?1 AND version = ?2", params![aid, n - 1], |r| r.get(0))
                    .optional()?;
                if let Some(prev) = previous.and_then(|b| serde_json::from_str::<Value>(&b).ok()) {
                    let changes = compat::compare(&prev, &v["schema"]);
                    v["compatibility"] = json!({"compared_to": n - 1, "verdict": compat::verdict(&changes), "changes": changes});
                }
                Ok(v)
            })
        })
        .await?;
    Ok(Json(v))
}

// ---------- validate, publish, rollback ----------

#[derive(Deserialize)]
struct ValidateBody {
    #[serde(flatten)]
    doc: DocInput,
    schema_version: Option<i64>,
    /// Also check the document against the schemas this environment's consumers declared.
    environment: Option<String>,
}

async fn validate(
    State(st): State<AppState>,
    user: User,
    Path((p, a)): Path<(String, String)>,
    Json(b): Json<ValidateBody>,
) -> ApiResult<Json<Value>> {
    let stale = st.settings.stale_after;
    let v = st
        .db
        .call(move |c| -> ApiResult<Value> {
            let (pid, _) = project_as(c, &user, &p, Role::Viewer)?;
            let aid = app_id(c, pid, &a)?;
            let doc = parse_input(&b.doc)?;
            let (_, n, schema) = load_schema(c, aid, b.schema_version)?;
            let report = schema.validate(&doc.value);
            let mut v = json!({"valid": report.is_valid(), "schema_version": n, "content_hash": doc.hash, "report": report});
            if let Some(e) = &b.environment {
                let (env, _) = env_id(c, pid, e)?;
                v["consumer_checks"] = json!(consumer_checks(c, aid, env, &doc.value, stale)?);
            }
            Ok(v)
        })
        .await?;
    st.metrics.validations.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    Ok(Json(v))
}

#[derive(Deserialize)]
struct PublishBody {
    #[serde(flatten)]
    doc: DocInput,
    schema_version: Option<i64>,
    message: String,
    /// Compare-and-swap: the seq the author based this on; 0 = "no version yet".
    expected_seq: Option<i64>,
    /// Publish even if running consumers declared a schema version this document does not satisfy.
    #[serde(default)]
    force: bool,
}

pub(crate) fn check_expected(h: &Option<Head>, expected: Option<i64>) -> ApiResult<()> {
    if let Some(exp) = expected {
        let actual = h.as_ref().map_or(0, |h| h.seq);
        if actual != exp {
            return Err(ApiError::conflict("head_moved", "the environment changed since you loaded it; reload and reapply your change")
                .with_details(json!({"expected_seq": exp, "actual_seq": actual})));
        }
    }
    Ok(())
}

/// Publish: a new version that becomes the head. Refused while a rollout is open there.
#[allow(clippy::too_many_arguments)]
fn insert_version(
    c: &Connection,
    s: &Scope,
    doc: &Document,
    schema_row: i64,
    parent: Option<&Head>,
    rollback_of: Option<i64>,
    promoted_from: Option<i64>,
    author: &str,
    message: &str,
    warnings: &Value,
) -> ApiResult<i64> {
    crate::rollout::require_none_open(c, s.app, s.env)?;
    let id = add_version(c, s.app, s.env, doc, schema_row, parent, rollback_of, promoted_from, author, message, warnings)?;
    set_head(c, s.app, s.env, id)?;
    Ok(id)
}

/// A new immutable version, without making it the head (a rollout does that when it completes).
#[allow(clippy::too_many_arguments)]
pub(crate) fn add_version(
    c: &Connection,
    app: i64,
    env: i64,
    doc: &Document,
    schema_row: i64,
    parent: Option<&Head>,
    rollback_of: Option<i64>,
    promoted_from: Option<i64>,
    author: &str,
    message: &str,
    warnings: &Value,
) -> ApiResult<i64> {
    let seq: i64 = c.query_row(
        "SELECT COALESCE(MAX(seq), 0) + 1 FROM versions WHERE application_id = ?1 AND environment_id = ?2",
        params![app, env],
        |r| r.get(0),
    )?;
    c.execute(
        "INSERT INTO versions (application_id, environment_id, seq, content, content_hash, schema_version_id, parent_id, rollback_of, promoted_from, author, message, warnings, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        params![app, env, seq, doc.canonical, doc.hash, schema_row, parent.map(|h| h.id), rollback_of, promoted_from, author, message, warnings.to_string(), now()],
    )?;
    Ok(c.last_insert_rowid())
}

pub(crate) fn set_head(c: &Connection, app: i64, env: i64, version: i64) -> rusqlite::Result<()> {
    c.execute(
        "INSERT INTO heads (application_id, environment_id, version_id, updated_at) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (application_id, environment_id) DO UPDATE SET version_id = excluded.version_id, updated_at = excluded.updated_at",
        params![app, env, version, now()],
    )?;
    Ok(())
}

async fn publish(
    State(st): State<AppState>,
    user: User,
    Path((p, a, e)): Path<(String, String, String)>,
    Json(b): Json<PublishBody>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    check_text("message", &b.message, 2000)?;
    let stale = st.settings.stale_after;
    let (v, app, env) = st
        .db
        .write(move |c| -> ApiResult<(Value, i64, i64)> {
            let s = scope(c, &user, &p, &a, &e, Role::Viewer)?;
            require_publish(&s)?;
            crate::rollout::require_none_open(c, s.app, s.env)?;
            let doc = parse_input(&b.doc)?;
            let (schema_row, n, schema) = load_schema(c, s.app, b.schema_version)?;
            let report = schema.validate(&doc.value);
            if !report.is_valid() {
                return Err(ApiError::invalid(format!("the document does not satisfy schema version {n}"))
                    .with_details(json!({"schema_version": n, "report": report})));
            }
            let h = head(c, s.app, s.env)?;
            check_expected(&h, b.expected_seq)?;
            if h.as_ref().is_some_and(|h| h.hash == doc.hash && h.schema_version_id == schema_row) {
                return Err(ApiError::conflict("unchanged", "identical to the current version; nothing to publish"));
            }
            let checks = consumer_checks(c, s.app, s.env, &doc.value, stale)?;
            let forced = require_compatible(&checks, b.force)?;
            let warnings = serde_json::to_value(&report.warnings).expect("serializes");
            let id = insert_version(c, &s, &doc, schema_row, h.as_ref(), None, None, &user.actor(), &b.message, &warnings)?;
            let mut v = version_json(c, id, false)?;
            v["consumer_checks"] = json!(checks);
            audit(
                c,
                &user.actor(),
                "version.published",
                Some(s.project),
                &format!("{a}@{e}#{}", v["seq"]),
                json!({"content_hash": doc.hash, "schema_version": n, "message": b.message, "forced_incompatible": forced}),
            )?;
            Ok((v, s.app, s.env))
        })
        .await?;
    st.notify.bump(app, env);
    st.metrics.publishes.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    Ok((StatusCode::CREATED, Json(v)))
}

#[derive(Deserialize)]
struct RollbackBody {
    to_seq: i64,
    message: String,
    expected_seq: Option<i64>,
}

async fn rollback(
    State(st): State<AppState>,
    user: User,
    Path((p, a, e)): Path<(String, String, String)>,
    Json(b): Json<RollbackBody>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    check_text("message", &b.message, 2000)?;
    let (v, app, env) = st
        .db
        .write(move |c| -> ApiResult<(Value, i64, i64)> {
            let s = scope(c, &user, &p, &a, &e, Role::Viewer)?;
            require_publish(&s)?;
            crate::rollout::require_none_open(c, s.app, s.env)?;
            let (target_id, content, schema_row): (i64, String, i64) = c
                .query_row(
                    "SELECT id, content, schema_version_id FROM versions WHERE application_id = ?1 AND environment_id = ?2 AND seq = ?3",
                    params![s.app, s.env, b.to_seq],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?
                .ok_or_else(|| ApiError::not_found(&format!("version {}", b.to_seq)))?;
            let h = head(c, s.app, s.env)?;
            check_expected(&h, b.expected_seq)?;
            if h.as_ref().is_some_and(|h| h.id == target_id) {
                return Err(ApiError::conflict("unchanged", format!("version {} is already the current version", b.to_seq)));
            }
            let value: Value = serde_json::from_str(&content).map_err(|_| ApiError::invalid("stored version is not JSON"))?;
            let doc = Document::from_value(value).map_err(|e| ApiError::invalid(e.to_string()))?;
            // The stored version was valid when published; re-check its integrity before re-serving it.
            let stored_hash: String = c.query_row("SELECT content_hash FROM versions WHERE id = ?1", [target_id], |r| r.get(0))?;
            if stored_hash != doc.hash {
                return Err(ApiError::conflict(
                    "integrity",
                    format!("version {} does not match its recorded hash; refusing to roll back to it", b.to_seq),
                ));
            }
            let (_, schema) = schema_by_row(c, schema_row)?;
            let warnings = serde_json::to_value(schema.validate(&doc.value).warnings).expect("serializes");
            let id = insert_version(c, &s, &doc, schema_row, h.as_ref(), Some(target_id), None, &user.actor(), &b.message, &warnings)?;
            let v = version_json(c, id, false)?;
            audit(
                c,
                &user.actor(),
                "version.rolled_back",
                Some(s.project),
                &format!("{a}@{e}#{}", v["seq"]),
                json!({"to_seq": b.to_seq, "content_hash": doc.hash, "message": b.message}),
            )?;
            Ok((v, s.app, s.env))
        })
        .await?;
    st.notify.bump(app, env);
    st.metrics.publishes.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    Ok((StatusCode::CREATED, Json(v)))
}

// ---------- compatibility ----------

/// `doc` checked against each schema version that the environment's active consumers declared
/// they were built for (ADR-002: exact compatibility is validation).
/// How many instance ids a consumer check names.
const INSTANCE_SAMPLE: i64 = 20;

pub(crate) fn consumer_checks(c: &Connection, app: i64, env: i64, doc: &Value, stale_after: Duration) -> ApiResult<Vec<Value>> {
    let mut s = c.prepare(
        "SELECT schema_version, COUNT(*) FROM consumers
         WHERE application_id = ?1 AND environment_id = ?2 AND last_seen >= ?3 AND schema_version IS NOT NULL
         GROUP BY schema_version ORDER BY schema_version",
    )?;
    let groups: Vec<(i64, i64)> =
        s.query_map(params![app, env, crate::db::ago(stale_after)], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
    // Which instances, so whoever is refused knows where to look; a sample, since a fleet can be large.
    let mut ids = c.prepare(
        "SELECT instance_id FROM consumers
         WHERE application_id = ?1 AND environment_id = ?2 AND last_seen >= ?3 AND schema_version = ?4
         ORDER BY instance_id LIMIT ?5",
    )?;
    let mut out = Vec::new();
    for (n, consumers) in groups {
        let instances: Vec<String> = ids
            .query_map(params![app, env, crate::db::ago(stale_after), n, INSTANCE_SAMPLE], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        out.push(match load_schema(c, app, Some(n)) {
            Ok((_, _, schema)) => {
                let report = schema.validate(doc);
                json!({"schema_version": n, "consumers": consumers, "instances": instances, "compatible": report.is_valid(), "report": report})
            }
            // Declared by the application but never pushed: nothing to check against.
            Err(_) => json!({"schema_version": n, "consumers": consumers, "instances": instances, "compatible": null}),
        });
    }
    Ok(out)
}

/// Refuse (unless forced) a document that running consumers would reject; the schema versions concerned.
pub(crate) fn require_compatible(checks: &[Value], force: bool) -> ApiResult<Vec<i64>> {
    let bad: Vec<i64> = checks.iter().filter(|c| c["compatible"] == false).filter_map(|c| c["schema_version"].as_i64()).collect();
    if !bad.is_empty() && !force {
        let list = bad.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(", ");
        return Err(ApiError::conflict(
            "incompatible_consumers",
            format!(
                "running instances built for schema version {list} would refuse this document; fix it, or publish with `force` to override"
            ),
        )
        .with_details(json!({ "consumer_checks": checks })));
    }
    Ok(bad)
}

/// What a schema change means: the explained differences from the previous version, and whether
/// each environment's current document still satisfies it.
fn schema_impact(c: &Connection, project: i64, app: i64, previous: Option<&Value>, raw: &Value, schema: &Schema) -> ApiResult<Value> {
    let changes = previous.map(|p| compat::compare(p, raw)).unwrap_or_default();
    let mut envs = Vec::new();
    let mut s = c.prepare("SELECT id, slug FROM environments WHERE project_id = ?1 ORDER BY position")?;
    let rows: Vec<(i64, String)> = s.query_map([project], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
    for (env, slug) in rows {
        if let Some(h) = head(c, app, env)? {
            let content: String = c.query_row("SELECT content FROM versions WHERE id = ?1", [h.id], |r| r.get(0))?;
            let doc: Value = serde_json::from_str(&content).map_err(|_| ApiError::invalid("stored version is not JSON"))?;
            let report = schema.validate(&doc);
            envs.push(json!({"environment": slug, "seq": h.seq, "valid": report.is_valid(), "report": report}));
        }
    }
    Ok(json!({"verdict": compat::verdict(&changes), "changes": changes, "environments": envs}))
}

fn latest_schema_raw(c: &Connection, app: i64) -> ApiResult<Option<(i64, Value)>> {
    let row: Option<(i64, String)> = c
        .query_row("SELECT version, body FROM schema_versions WHERE application_id = ?1 ORDER BY version DESC LIMIT 1", [app], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .optional()?;
    row.map(|(n, body)| Ok((n, serde_json::from_str(&body).map_err(|_| ApiError::invalid("stored schema is not JSON"))?))).transpose()
}

#[derive(Deserialize)]
struct SchemaCheckBody {
    schema: Value,
}

/// What pushing this schema would mean, without pushing it.
async fn check_schema(
    State(st): State<AppState>,
    user: User,
    Path((p, a)): Path<(String, String)>,
    Json(b): Json<SchemaCheckBody>,
) -> ApiResult<Json<Value>> {
    let schema = Schema::compile(&b.schema).map_err(|e| ApiError::invalid(e.to_string()))?;
    let v = st
        .db
        .call(move |c| -> ApiResult<Value> {
            let (pid, _) = project_as(c, &user, &p, Role::Viewer)?;
            let aid = app_id(c, pid, &a)?;
            let previous = latest_schema_raw(c, aid)?;
            let mut impact = schema_impact(c, pid, aid, previous.as_ref().map(|p| &p.1), &b.schema, &schema)?;
            impact["compared_to"] = json!(previous.map(|p| p.0));
            Ok(impact)
        })
        .await?;
    Ok(Json(v))
}

// ---------- promotion ----------

#[derive(Deserialize)]
struct PromoteQuery {
    from: String,
}

#[derive(Deserialize)]
struct PromoteBody {
    from: String,
    message: String,
    expected_seq: Option<i64>,
    /// The source version that was reviewed: refuse if the source has moved on since.
    expected_source_seq: Option<i64>,
    #[serde(default)]
    force: bool,
}

struct Plan {
    json: Value,
    doc: Document,
    schema_row: i64,
    source: i64,
    target: Option<Head>,
    checks: Vec<Value>,
}

/// The document the source environment's current version becomes in the target environment.
fn plan_promotion(c: &Connection, s: &Scope, from: &str, to: &str, stale_after: Duration) -> ApiResult<Plan> {
    let (from_env, _) = env_id(c, s.project, from)?;
    if from_env == s.env {
        return Err(ApiError::invalid("promote from another environment"));
    }
    let src = head(c, s.app, from_env)?.ok_or_else(|| ApiError::conflict("nothing_to_promote", format!("{from} has no version yet")))?;
    let (src_doc, _) = doc_and_secrets(c, src.id)?;
    let (schema_n, schema) = schema_by_row(c, src.schema_version_id)?;
    let target = head(c, s.app, s.env)?;
    let tgt_doc = target.as_ref().map(|h| doc_and_secrets(c, h.id)).transpose()?.map(|d| d.0);
    let p = schema.promote(&src_doc, tgt_doc.as_ref());
    let doc = Document::from_value(p.document).map_err(|e| ApiError::invalid(e.to_string()))?;
    let report = schema.validate(&doc.value);
    let checks = consumer_checks(c, s.app, s.env, &doc.value, stale_after)?;
    let before = tgt_doc.clone().unwrap_or_else(|| json!({}));
    let mut changes = diff::diff(&before, &doc.value);
    let mut secrets = schema.secret_pointers(&doc.value);
    secrets.extend(schema.secret_pointers(&before));
    diff::mask(&mut changes, &secrets);
    let json = json!({
        "from": {"environment": from, "seq": src.seq},
        "to": {"environment": to, "seq": target.as_ref().map(|h| h.seq)},
        "schema_version": schema_n,
        "content_hash": doc.hash,
        "unchanged": target.as_ref().is_some_and(|h| h.hash == doc.hash),
        "kept": p.kept,
        "left_out": p.left_out,
        "valid": report.is_valid(),
        "report": report,
        "consumer_checks": checks,
        "changes": changes,
    });
    Ok(Plan { json, doc, schema_row: src.schema_version_id, source: src.id, target, checks })
}

/// Preview: what promoting would publish. Changes nothing.
async fn preview_promotion(
    State(st): State<AppState>,
    user: User,
    Path((p, a, e)): Path<(String, String, String)>,
    Query(q): Query<PromoteQuery>,
) -> ApiResult<Json<Value>> {
    let stale = st.settings.stale_after;
    let v = st
        .db
        .call(move |c| -> ApiResult<Value> {
            let s = scope(c, &user, &p, &a, &e, Role::Viewer)?;
            Ok(plan_promotion(c, &s, &q.from, &e, stale)?.json)
        })
        .await?;
    Ok(Json(v))
}

async fn promote(
    State(st): State<AppState>,
    user: User,
    Path((p, a, e)): Path<(String, String, String)>,
    Json(b): Json<PromoteBody>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    check_text("message", &b.message, 2000)?;
    let stale = st.settings.stale_after;
    let (v, app, env) = st
        .db
        .write(move |c| -> ApiResult<(Value, i64, i64)> {
            let s = scope(c, &user, &p, &a, &e, Role::Viewer)?;
            require_publish(&s)?;
            crate::rollout::require_none_open(c, s.app, s.env)?;
            let plan = plan_promotion(c, &s, &b.from, &e, stale)?;
            let source_seq = plan.json["from"]["seq"].as_i64().unwrap_or(0);
            if let Some(exp) = b.expected_source_seq.filter(|exp| *exp != source_seq) {
                return Err(ApiError::conflict(
                    "source_moved",
                    format!("{} changed since you reviewed it; review the new version, then promote again", b.from),
                )
                .with_details(json!({"expected_source_seq": exp, "actual_source_seq": source_seq})));
            }
            if plan.json["valid"] != true {
                // Not `changes`: error bodies carry no document values.
                let details = json!({
                    "schema_version": plan.json["schema_version"],
                    "report": plan.json["report"],
                    "kept": plan.json["kept"],
                    "left_out": plan.json["left_out"],
                });
                return Err(ApiError::invalid(format!(
                    "the promoted document does not satisfy schema version {}",
                    plan.json["schema_version"]
                ))
                .with_details(details));
            }
            check_expected(&plan.target, b.expected_seq)?;
            if plan.json["unchanged"] == true {
                return Err(ApiError::conflict("unchanged", format!("{e} already has this configuration")));
            }
            let forced = require_compatible(&plan.checks, b.force)?;
            let warnings = serde_json::to_value(&plan.json["report"]["warnings"]).expect("serializes");
            let id = insert_version(
                c,
                &s,
                &plan.doc,
                plan.schema_row,
                plan.target.as_ref(),
                None,
                Some(plan.source),
                &user.actor(),
                &b.message,
                &warnings,
            )?;
            let mut v = version_json(c, id, false)?;
            v["consumer_checks"] = json!(plan.checks);
            audit(
                c,
                &user.actor(),
                "version.promoted",
                Some(s.project),
                &format!("{a}@{e}#{}", v["seq"]),
                json!({"from": plan.json["from"], "content_hash": plan.doc.hash, "message": b.message, "forced_incompatible": forced}),
            )?;
            Ok((v, s.app, s.env))
        })
        .await?;
    st.notify.bump(app, env);
    st.metrics.publishes.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    Ok((StatusCode::CREATED, Json(v)))
}

#[derive(Deserialize)]
struct Page {
    limit: Option<i64>,
    before: Option<i64>,
}

async fn list_versions(
    State(st): State<AppState>,
    user: User,
    Path((p, a, e)): Path<(String, String, String)>,
    Query(q): Query<Page>,
) -> ApiResult<Json<Value>> {
    let v = st
        .db
        .call(move |c| -> ApiResult<Value> {
            let s = scope(c, &user, &p, &a, &e, Role::Viewer)?;
            let limit = q.limit.unwrap_or(50).clamp(1, 500);
            let mut stmt = c.prepare(
                "SELECT id FROM versions WHERE application_id = ?1 AND environment_id = ?2 AND seq < ?3 ORDER BY seq DESC LIMIT ?4",
            )?;
            let ids: Vec<i64> = stmt
                .query_map(params![s.app, s.env, q.before.unwrap_or(i64::MAX), limit], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            let versions = ids.into_iter().map(|id| version_json(c, id, false)).collect::<ApiResult<Vec<_>>>()?;
            Ok(json!({ "versions": versions }))
        })
        .await?;
    Ok(Json(v))
}

fn version_id_by_seq(c: &Connection, s: &Scope, seq: i64) -> ApiResult<i64> {
    c.query_row("SELECT id FROM versions WHERE application_id = ?1 AND environment_id = ?2 AND seq = ?3", params![s.app, s.env, seq], |r| {
        r.get(0)
    })
    .optional()?
    .ok_or_else(|| ApiError::not_found(&format!("version {seq}")))
}

async fn get_version(
    State(st): State<AppState>,
    user: User,
    Path((p, a, e, seq)): Path<(String, String, String, i64)>,
) -> ApiResult<Json<Value>> {
    let v = st
        .db
        .call(move |c| -> ApiResult<Value> {
            let s = scope(c, &user, &p, &a, &e, Role::Viewer)?;
            let id = version_id_by_seq(c, &s, seq)?;
            version_json(c, id, true)
        })
        .await?;
    Ok(Json(v))
}

/// (document, secret pointers) for a version id.
pub(crate) fn doc_and_secrets(c: &Connection, id: i64) -> ApiResult<(Value, Vec<String>)> {
    let (content, schema_row): (String, i64) =
        c.query_row("SELECT content, schema_version_id FROM versions WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))?;
    let doc: Value = serde_json::from_str(&content).map_err(|_| ApiError::invalid("stored version is not JSON"))?;
    let (_, schema) = schema_by_row(c, schema_row)?;
    let secrets = schema.secret_pointers(&doc);
    Ok((doc, secrets))
}

fn diff_json(c: &Connection, from: Option<i64>, to: i64) -> ApiResult<Value> {
    let (b, mut secrets) = doc_and_secrets(c, to)?;
    let a = match from {
        Some(id) => {
            let (a, more) = doc_and_secrets(c, id)?;
            secrets.extend(more);
            a
        }
        None => json!({}),
    };
    let mut changes = diff::diff(&a, &b);
    diff::mask(&mut changes, &secrets);
    Ok(json!({ "changes": changes }))
}

#[derive(Deserialize)]
struct DiffQuery {
    from: Option<i64>,
    to: Option<i64>,
}

async fn diff_versions(
    State(st): State<AppState>,
    user: User,
    Path((p, a, e)): Path<(String, String, String)>,
    Query(q): Query<DiffQuery>,
) -> ApiResult<Json<Value>> {
    let v = st
        .db
        .call(move |c| -> ApiResult<Value> {
            let s = scope(c, &user, &p, &a, &e, Role::Viewer)?;
            let h = head(c, s.app, s.env)?.ok_or_else(|| ApiError::not_found("published version"))?;
            let to_seq = q.to.unwrap_or(h.seq);
            let from_seq = q.from.or(if to_seq > 1 { Some(to_seq - 1) } else { None });
            let to = version_id_by_seq(c, &s, to_seq)?;
            let from = from_seq.map(|f| version_id_by_seq(c, &s, f)).transpose()?;
            let mut d = diff_json(c, from, to)?;
            d["from_seq"] = json!(from_seq);
            d["to_seq"] = json!(to_seq);
            Ok(d)
        })
        .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct EnvDiffQuery {
    from_env: String,
    to_env: String,
}

async fn diff_envs(
    State(st): State<AppState>,
    user: User,
    Path((p, a)): Path<(String, String)>,
    Query(q): Query<EnvDiffQuery>,
) -> ApiResult<Json<Value>> {
    let v = st
        .db
        .call(move |c| -> ApiResult<Value> {
            let (pid, _) = project_as(c, &user, &p, Role::Viewer)?;
            let aid = app_id(c, pid, &a)?;
            let (fe, _) = env_id(c, pid, &q.from_env)?;
            let (te, _) = env_id(c, pid, &q.to_env)?;
            let fh = head(c, aid, fe)?.ok_or_else(|| ApiError::not_found(&format!("published version in {}", q.from_env)))?;
            let th = head(c, aid, te)?.ok_or_else(|| ApiError::not_found(&format!("published version in {}", q.to_env)))?;
            let mut d = diff_json(c, Some(fh.id), th.id)?;
            d["from"] = json!({"environment": q.from_env, "seq": fh.seq});
            d["to"] = json!({"environment": q.to_env, "seq": th.seq});
            Ok(d)
        })
        .await?;
    Ok(Json(v))
}

// ---------- consumers ----------

#[derive(Deserialize)]
struct ConsumerFilter {
    state: Option<String>,
}

async fn list_consumers(
    State(st): State<AppState>,
    user: User,
    Path((p, a, e)): Path<(String, String, String)>,
    Query(f): Query<ConsumerFilter>,
) -> ApiResult<Json<Value>> {
    let stale_after = st.settings.stale_after;
    let v = st
        .db
        .call(move |c| -> ApiResult<Value> {
            let s = scope(c, &user, &p, &a, &e, Role::Viewer)?;
            let h = head(c, s.app, s.env)?;
            let cutoff = crate::db::ago(stale_after);
            let mut stmt = c.prepare(
                "SELECT c.id, c.instance_id, c.app_version, c.schema_version, c.labels, c.first_seen, c.last_seen, rv.seq,
                        a.state, a.reason, a.updated_at, c.last_seen < ?4
                 FROM consumers c
                 LEFT JOIN versions rv ON rv.id = c.running_version_id
                 LEFT JOIN adoptions a ON a.consumer_id = c.id AND a.version_id = ?3
                 WHERE c.application_id = ?1 AND c.environment_id = ?2 ORDER BY c.instance_id",
            )?;
            let has_head = h.is_some();
            let rows: Vec<Value> = stmt
                .query_map(params![s.app, s.env, h.as_ref().map(|h| h.id), cutoff], |r| {
                    let state: Option<String> = r.get(8)?;
                    Ok(json!({
                        "id": r.get::<_, i64>(0)?, "instance_id": r.get::<_, String>(1)?, "app_version": r.get::<_, Option<String>>(2)?,
                        "schema_version": r.get::<_, Option<i64>>(3)?,
                        "labels": serde_json::from_str::<Value>(&r.get::<_, String>(4)?).unwrap_or(json!({})),
                        "first_seen": r.get::<_, String>(5)?, "last_seen": r.get::<_, String>(6)?, "running_seq": r.get::<_, Option<i64>>(7)?,
                        "head_state": if has_head { Some(state.unwrap_or_else(|| "pending".into())) } else { None },
                        "head_reason": r.get::<_, Option<String>>(9)?, "head_updated_at": r.get::<_, Option<String>>(10)?,
                        "stale": r.get::<_, bool>(11)?,
                    }))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
                .into_iter()
                .filter(|v| match f.state.as_deref() {
                    None => true,
                    Some("stale") => v["stale"] == json!(true),
                    Some(st) => v["head_state"] == json!(st) && v["stale"] == json!(false),
                })
                .collect();
            Ok(json!({"head_seq": h.map(|h| h.seq), "consumers": rows, "summary": adoption_summary(c, s.app, s.env, stale_after)?}))
        })
        .await?;
    Ok(Json(v))
}

async fn get_consumer(
    State(st): State<AppState>,
    user: User,
    Path((p, a, e, id)): Path<(String, String, String, i64)>,
) -> ApiResult<Json<Value>> {
    let v = st
        .db
        .call(move |c| -> ApiResult<Value> {
            let s = scope(c, &user, &p, &a, &e, Role::Viewer)?;
            let base = c
                .query_row(
                    "SELECT c.instance_id, c.app_version, c.schema_version, c.labels, c.first_seen, c.last_seen, rv.seq
                     FROM consumers c LEFT JOIN versions rv ON rv.id = c.running_version_id
                     WHERE c.id = ?1 AND c.application_id = ?2 AND c.environment_id = ?3",
                    params![id, s.app, s.env],
                    |r| {
                        Ok(json!({"id": id, "instance_id": r.get::<_, String>(0)?, "app_version": r.get::<_, Option<String>>(1)?,
                                  "schema_version": r.get::<_, Option<i64>>(2)?,
                                  "labels": serde_json::from_str::<Value>(&r.get::<_, String>(3)?).unwrap_or(json!({})),
                                  "first_seen": r.get::<_, String>(4)?, "last_seen": r.get::<_, String>(5)?, "running_seq": r.get::<_, Option<i64>>(6)?}))
                    },
                )
                .optional()?
                .ok_or_else(|| ApiError::not_found("consumer"))?;
            let mut stmt = c.prepare(
                "SELECT v.seq, a.state, a.reason, a.updated_at, a.delivered_at, a.applied_at, a.confirmed_at, a.rejected_at, a.failed_at
                 FROM adoptions a JOIN versions v ON v.id = a.version_id WHERE a.consumer_id = ?1 ORDER BY v.seq DESC LIMIT 50",
            )?;
            let adoptions: Vec<Value> = stmt
                .query_map([id], |r| {
                    Ok(json!({"seq": r.get::<_, i64>(0)?, "state": r.get::<_, String>(1)?, "reason": r.get::<_, Option<String>>(2)?, "updated_at": r.get::<_, String>(3)?,
                              "delivered_at": r.get::<_, Option<String>>(4)?, "applied_at": r.get::<_, Option<String>>(5)?, "confirmed_at": r.get::<_, Option<String>>(6)?,
                              "rejected_at": r.get::<_, Option<String>>(7)?, "failed_at": r.get::<_, Option<String>>(8)?}))
                })?
                .collect::<rusqlite::Result<_>>()?;
            let mut stmt = c.prepare(
                "SELECT v.seq, e.state, e.outcome, e.reason, e.at FROM adoption_events e JOIN versions v ON v.id = e.version_id
                 WHERE e.consumer_id = ?1 ORDER BY e.id DESC LIMIT 100",
            )?;
            let events: Vec<Value> = stmt
                .query_map([id], |r| {
                    Ok(json!({"seq": r.get::<_, i64>(0)?, "state": r.get::<_, String>(1)?, "outcome": r.get::<_, String>(2)?, "reason": r.get::<_, Option<String>>(3)?, "at": r.get::<_, String>(4)?}))
                })?
                .collect::<rusqlite::Result<_>>()?;
            let mut v = base;
            v["adoptions"] = json!(adoptions);
            v["events"] = json!(events);
            Ok(v)
        })
        .await?;
    Ok(Json(v))
}

// ---------- consumer tokens ----------

async fn create_consumer_token(
    State(st): State<AppState>,
    user: User,
    Path((p, a, e)): Path<(String, String, String)>,
    Json(b): Json<NewToken>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    check_text("name", &b.name, 100)?;
    let expires = expiry(&user, b.expires_in_days)?;
    let (token, hash, prefix) = auth::new_token("consumer");
    let id = st
        .db
        .write(move |c| -> ApiResult<i64> {
            let s = scope(c, &user, &p, &a, &e, Role::Maintainer)?;
            // A consumer token reads the environment's documents and reports for its fleet.
            if s.protected && s.role < Role::Approver {
                return Err(ApiError::forbidden("consumer tokens for a protected environment need the approver role"));
            }
            c.execute(
                "INSERT INTO tokens (kind, name, hash, prefix, application_id, environment_id, created_by, created_at, expires_at)
                 VALUES ('consumer', ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![b.name, hash, prefix, s.app, s.env, user.actor(), now(), expires],
            )?;
            let id = c.last_insert_rowid();
            audit(
                c,
                &user.actor(),
                "consumer_token.created",
                Some(s.project),
                &format!("{a}@{e}/token:{id}"),
                json!({"name": b.name, "expires_at": expires}),
            )?;
            Ok(id)
        })
        .await?;
    Ok((StatusCode::CREATED, Json(json!({"id": id, "token": token}))))
}

async fn list_consumer_tokens(
    State(st): State<AppState>,
    user: User,
    Path((p, a, e)): Path<(String, String, String)>,
) -> ApiResult<Json<Value>> {
    let v = st
        .db
        .call(move |c| -> ApiResult<Value> {
            let s = scope(c, &user, &p, &a, &e, Role::Viewer)?;
            let rows = token_rows(
                c,
                &format!(
                    "SELECT {TOKEN_COLS} FROM tokens WHERE kind = 'consumer' AND application_id = ?1 AND environment_id = ?2 ORDER BY id"
                ),
                params![s.app, s.env],
            )?;
            Ok(json!({ "tokens": rows }))
        })
        .await?;
    Ok(Json(v))
}

async fn revoke_consumer_token(State(st): State<AppState>, user: User, Path((p, id)): Path<(String, i64)>) -> ApiResult<StatusCode> {
    st.db
        .write(move |c| -> ApiResult<()> {
            let (pid, role) = project_as(c, &user, &p, Role::Maintainer)?;
            let protected: bool = c
                .query_row(
                    "SELECT e.protected FROM tokens t JOIN environments e ON e.id = t.environment_id
                     WHERE t.id = ?1 AND t.kind = 'consumer' AND e.project_id = ?2",
                    params![id, pid],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or_else(|| ApiError::not_found("token"))?;
            // Revoking a protected environment's token cuts its fleet off: as weighty as publishing there.
            if protected && role < Role::Approver {
                return Err(ApiError::forbidden("revoking a token of a protected environment needs the approver role"));
            }
            c.execute("UPDATE tokens SET revoked_at = COALESCE(revoked_at, ?1) WHERE id = ?2", params![now(), id])?;
            audit(c, &user.actor(), "consumer_token.revoked", Some(pid), &format!("token:{id}"), json!({}))?;
            Ok(())
        })
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---------- audit & overview ----------

#[derive(Deserialize)]
struct AuditPage {
    limit: Option<i64>,
    /// Newest first, older than this id.
    before: Option<i64>,
    /// Oldest first, newer than this id: for exporting, resumable from the last id seen.
    after: Option<i64>,
}

fn audit_rows(c: &Connection, project: Option<i64>, q: &AuditPage) -> ApiResult<Vec<Value>> {
    let (filter, order, from) = match (q.after, q.before) {
        (Some(_), Some(_)) => return Err(ApiError::invalid("give `after` or `before`, not both")),
        (Some(after), None) => ("a.id > ?2", "ASC", after),
        (None, before) => ("a.id < ?2", "DESC", before.unwrap_or(i64::MAX)),
    };
    // `filter` and `order` are the fixed strings above, never input.
    let mut s = c.prepare(&format!(
        "SELECT a.id, a.at, a.actor, a.action, p.slug, a.target, a.details FROM audit_events a LEFT JOIN projects p ON p.id = a.project_id
         WHERE (?1 IS NULL OR a.project_id = ?1) AND {filter} ORDER BY a.id {order} LIMIT ?3"
    ))?;
    let rows = s.query_map(params![project, from, q.limit.unwrap_or(100).clamp(1, 1000)], |r| {
        Ok(json!({"id": r.get::<_, i64>(0)?, "at": r.get::<_, String>(1)?, "actor": r.get::<_, String>(2)?, "action": r.get::<_, String>(3)?,
                  "project": r.get::<_, Option<String>>(4)?, "target": r.get::<_, String>(5)?,
                  "details": serde_json::from_str::<Value>(&r.get::<_, String>(6)?).unwrap_or(Value::Null)}))
    })?
    .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

async fn audit_project(
    State(st): State<AppState>,
    user: User,
    Path(p): Path<String>,
    Query(q): Query<AuditPage>,
) -> ApiResult<Json<Value>> {
    let v = st
        .db
        .call(move |c| -> ApiResult<Value> {
            let (pid, _) = project_as(c, &user, &p, Role::Viewer)?;
            Ok(json!({ "events": audit_rows(c, Some(pid), &q)? }))
        })
        .await?;
    Ok(Json(v))
}

async fn audit_all(State(st): State<AppState>, user: User, Query(q): Query<AuditPage>) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    let v = st.db.call(move |c| -> ApiResult<Value> { Ok(json!({ "events": audit_rows(c, None, &q)? })) }).await?;
    Ok(Json(v))
}

/// For diagnostics: who is asking, and the server's version, settings and clock.
async fn server_info(State(st): State<AppState>, user: User) -> Json<Value> {
    Json(json!({
        "version": env!("CARGO_PKG_VERSION"),
        "database_schema": crate::db::SCHEMA_VERSION,
        "time": now(),
        "stale_after_seconds": st.settings.stale_after.as_secs(),
        "user": {"username": user.username, "is_admin": user.is_admin, "via": if user.via_session { "session" } else { "api token" }},
    }))
}

async fn overview(State(st): State<AppState>, user: User) -> ApiResult<Json<Value>> {
    let stale = st.settings.stale_after;
    let v = st
        .db
        .call(move |c| -> ApiResult<Value> {
            let mut s = c.prepare(
                "SELECT p.id, p.slug, p.name FROM projects p WHERE ?1 OR EXISTS (SELECT 1 FROM memberships m WHERE m.project_id = p.id AND m.user_id = ?2) ORDER BY p.slug",
            )?;
            let projects: Vec<(i64, String, String)> = s
                .query_map(params![user.is_admin, user.id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<rusqlite::Result<_>>()?;
            let mut out = Vec::new();
            for (pid, slug, name) in projects {
                let mut s = c.prepare("SELECT id, slug FROM applications WHERE project_id = ?1 ORDER BY slug")?;
                let apps: Vec<(i64, String)> = s.query_map([pid], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
                let mut s = c.prepare("SELECT id, slug, protected FROM environments WHERE project_id = ?1 ORDER BY position")?;
                let envs: Vec<(i64, String, bool)> = s.query_map([pid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
                let mut app_rows = Vec::new();
                for (aid, aslug) in apps {
                    let mut cells = Vec::new();
                    for (eid, eslug, protected) in &envs {
                        cells.push(json!({"environment": eslug, "protected": protected, "adoption": adoption_summary(c, aid, *eid, stale)?}));
                    }
                    app_rows.push(json!({"slug": aslug, "environments": cells}));
                }
                out.push(json!({"slug": slug, "name": name, "environments": envs.iter().map(|e| &e.1).collect::<Vec<_>>(), "applications": app_rows}));
            }
            Ok(json!({ "projects": out }))
        })
        .await?;
    Ok(Json(v))
}
