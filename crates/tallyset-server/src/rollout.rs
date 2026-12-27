//! Progressive delivery (ADR-008): rollouts, the clock that moves them, and which instances are
//! told the new version. Membership and decisions are pure functions in `tallyset_core::rollout`;
//! this module stores state, enforces who may do what, and records every step.

use crate::AppState;
use crate::api::{self, DocInput};
use crate::auth::{Role, User};
use crate::db::{now, ts};
use crate::error::{ApiError, ApiResult};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::time::Duration;
use tallyset_core::document::Document;
use tallyset_core::rollout::{self, Decision, Health, OnFailure, Policy};

/// States of a rollout that is not over.
const OPEN: &str = "'pending_approval', 'scheduled', 'running', 'paused'";
/// States in which selected instances are told the new version.
const LIVE: [&str; 2] = ["running", "paused"];
/// Who acts when the policy decides.
const SERVER: &str = "tallyset:rollout";

pub fn router() -> Router<AppState> {
    let base = "/projects/{p}/apps/{a}/envs/{e}/rollouts";
    Router::new()
        .route(base, get(list).post(create))
        .route(&format!("{base}/{{id}}"), get(show))
        .route(&format!("{base}/{{id}}/{{action}}"), post(act))
}

#[derive(Debug, Clone)]
struct Rollout {
    id: i64,
    app: i64,
    env: i64,
    version_id: i64,
    baseline: i64,
    policy: Policy,
    selector: BTreeMap<String, String>,
    state: String,
    step: usize,
    step_started_at: Option<String>,
    start_at: Option<String>,
    created_by_user: i64,
}

impl Rollout {
    fn percent(&self) -> u32 {
        self.policy.steps.get(self.step).copied().unwrap_or(100)
    }

    fn live(&self) -> bool {
        LIVE.contains(&self.state.as_str())
    }
}

const COLS: &str = "id, application_id, environment_id, version_id, baseline_version_id, policy, selector, state, step, step_started_at, start_at, created_by_user";

fn from_row(r: &rusqlite::Row) -> rusqlite::Result<Rollout> {
    let bad = |i, e: serde_json::Error| rusqlite::Error::FromSqlConversionFailure(i, rusqlite::types::Type::Text, Box::new(e));
    Ok(Rollout {
        id: r.get(0)?,
        app: r.get(1)?,
        env: r.get(2)?,
        version_id: r.get(3)?,
        baseline: r.get(4)?,
        policy: serde_json::from_str(&r.get::<_, String>(5)?).map_err(|e| bad(5, e))?,
        selector: serde_json::from_str(&r.get::<_, String>(6)?).map_err(|e| bad(6, e))?,
        state: r.get(7)?,
        step: r.get::<_, i64>(8)? as usize,
        step_started_at: r.get(9)?,
        start_at: r.get(10)?,
        created_by_user: r.get(11)?,
    })
}

fn open(c: &Connection, app: i64, env: i64) -> rusqlite::Result<Option<Rollout>> {
    c.query_row(
        &format!("SELECT {COLS} FROM rollouts WHERE application_id = ?1 AND environment_id = ?2 AND state IN ({OPEN})"),
        params![app, env],
        from_row,
    )
    .optional()
}

/// Publishing, promoting and rolling back go through here: not while a rollout is open.
pub(crate) fn require_none_open(c: &Connection, app: i64, env: i64) -> ApiResult<()> {
    if let Some(r) = open(c, app, env)? {
        return Err(ApiError::conflict(
            "rollout_active",
            format!("rollout #{} is {} here; let it complete, or abort it, first", r.id, r.state),
        )
        .with_details(json!({"rollout": r.id, "state": r.state})));
    }
    Ok(())
}

/// The version a live rollout assigns to this instance; `None` means the head.
pub(crate) fn assigned(c: &Connection, app: i64, env: i64, consumer: i64, instance: &str) -> rusqlite::Result<Option<i64>> {
    let Some(r) = open(c, app, env)?.filter(Rollout::live) else { return Ok(None) };
    let labels: String = c.query_row("SELECT labels FROM consumers WHERE id = ?1", [consumer], |r| r.get(0))?;
    let labels: BTreeMap<String, String> = serde_json::from_str(&labels).unwrap_or_default();
    Ok(rollout::selected(r.id, instance, r.percent(), rollout::matches(&r.selector, &labels)).then_some(r.version_id))
}

/// How the instances selected now are doing with the new version, plus fleet counts. An instance
/// that was told the new version and then stopped reporting without confirming it counts as failed:
/// a version that crashes the application on load shows up as silence, not as a report.
struct Counts {
    health: Health,
    eligible: u32,
    active: u32,
}

fn counts(c: &Connection, r: &Rollout, stale_after: Duration) -> rusqlite::Result<Counts> {
    let mut s = c.prepare(
        "SELECT c.instance_id, c.labels, a.state, c.last_seen >= ?4 FROM consumers c
         LEFT JOIN adoptions a ON a.consumer_id = c.id AND a.version_id = ?3
         WHERE c.application_id = ?1 AND c.environment_id = ?2 AND (c.last_seen >= ?4 OR a.state IS NOT NULL)",
    )?;
    let rows = s.query_map(params![r.app, r.env, r.version_id, crate::db::ago(stale_after)], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, Option<String>>(2)?, row.get::<_, bool>(3)?))
    })?;
    let mut out = Counts { health: Health::default(), eligible: 0, active: 0 };
    for row in rows {
        let (id, labels, state, active) = row?;
        out.active += u32::from(active);
        let labels: BTreeMap<String, String> = serde_json::from_str(&labels).unwrap_or_default();
        let eligible = rollout::matches(&r.selector, &labels);
        out.eligible += u32::from(eligible);
        if rollout::selected(r.id, &id, r.percent(), eligible) {
            out.health.targeted += 1;
            match state.as_deref() {
                Some("confirmed") => out.health.confirmed += 1,
                Some("rejected" | "failed") => out.health.failed += 1,
                Some(_) if !active => out.health.failed += 1,
                _ => {}
            }
        }
    }
    Ok(out)
}

fn held_seconds(since: Option<&str>) -> u64 {
    since.and_then(|s| s.parse::<jiff::Timestamp>().ok()).map_or(0, |t| (jiff::Timestamp::now() - t).as_secs().max(0) as u64)
}

/// Append to the rollout's history and the audit log.
fn record(c: &Connection, r: &Rollout, actor: Option<&str>, action: &str, detail: Value) -> ApiResult<()> {
    c.execute(
        "INSERT INTO rollout_events (rollout_id, at, actor, action, step, percent, detail) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![r.id, now(), actor, action, r.step as i64, r.percent(), detail.to_string()],
    )?;
    let (project, target): (i64, String) = c.query_row(
        "SELECT a.project_id, a.slug || '@' || e.slug FROM applications a, environments e WHERE a.id = ?1 AND e.id = ?2",
        params![r.app, r.env],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let mut details = detail;
    details["step"] = json!(r.step);
    details["percent"] = json!(r.percent());
    api::audit(c, actor.unwrap_or(SERVER), &format!("rollout.{action}"), Some(project), &format!("{target} rollout #{}", r.id), details)?;
    Ok(())
}

fn health_json(n: &Counts) -> Value {
    json!({"targeted": n.health.targeted, "confirmed": n.health.confirmed, "failed": n.health.failed, "eligible": n.eligible, "active": n.active})
}

fn start(c: &Connection, r: &mut Rollout, actor: Option<&str>) -> ApiResult<()> {
    let t = now();
    c.execute("UPDATE rollouts SET state = 'running', step = 0, step_started_at = ?2, updated_at = ?2 WHERE id = ?1", params![r.id, t])?;
    (r.state, r.step, r.step_started_at) = ("running".into(), 0, Some(t));
    record(c, r, actor, "started", json!({}))
}

fn advance(c: &Connection, r: &mut Rollout, actor: Option<&str>, why: Value) -> ApiResult<()> {
    if r.step + 1 >= r.policy.steps.len() {
        return complete(c, r, actor, why);
    }
    let t = now();
    r.step += 1;
    c.execute(
        "UPDATE rollouts SET state = 'running', step = ?2, step_started_at = ?3, updated_at = ?3 WHERE id = ?1",
        params![r.id, r.step as i64, t],
    )?;
    (r.state, r.step_started_at) = ("running".into(), Some(t));
    record(c, r, actor, "advanced", why)
}

fn complete(c: &Connection, r: &mut Rollout, actor: Option<&str>, why: Value) -> ApiResult<()> {
    api::set_head(c, r.app, r.env, r.version_id)?;
    r.step = r.policy.steps.len() - 1;
    c.execute(
        "UPDATE rollouts SET state = 'completed', step = ?2, updated_at = ?3, ended_at = ?3 WHERE id = ?1",
        params![r.id, r.step as i64, now()],
    )?;
    r.state = "completed".into();
    record(c, r, actor, "completed", why)
}

fn pause(c: &Connection, r: &mut Rollout, actor: Option<&str>, why: Value) -> ApiResult<()> {
    c.execute("UPDATE rollouts SET state = 'paused', updated_at = ?2 WHERE id = ?1", params![r.id, now()])?;
    r.state = "paused".into();
    record(c, r, actor, "paused", why)
}

/// End the rollout. If instances were told the new version, publish the baseline's content again as
/// a new version (like any rollback), so history and running versions only move forward.
fn end(c: &Connection, r: &mut Rollout, actor: Option<&str>, state: &str, why: Value) -> ApiResult<()> {
    let restored = if r.live() {
        let (content, schema_row, seq): (String, i64, i64) =
            c.query_row("SELECT content, schema_version_id, seq FROM versions WHERE id = ?1", [r.baseline], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?;
        let value: Value = serde_json::from_str(&content).map_err(|_| ApiError::invalid("stored version is not JSON"))?;
        let doc = Document::from_value(value).map_err(|e| ApiError::invalid(e.to_string()))?;
        let head = api::head(c, r.app, r.env)?;
        let message = format!("rollout #{} {}: back to #{seq}", r.id, state.replace('_', " "));
        let id = api::add_version(
            c,
            r.app,
            r.env,
            &doc,
            schema_row,
            head.as_ref(),
            Some(r.baseline),
            None,
            actor.unwrap_or(SERVER),
            &message,
            &json!([]),
        )?;
        api::set_head(c, r.app, r.env, id)?;
        Some(id)
    } else {
        None
    };
    c.execute(
        "UPDATE rollouts SET state = ?2, updated_at = ?3, ended_at = ?3, restored_version_id = ?4 WHERE id = ?1",
        params![r.id, state, now(), restored],
    )?;
    r.state = state.into();
    record(c, r, actor, state, why)
}

/// Move every due rollout one step on. Returns the environments whose instances must be woken.
fn tick(c: &Connection, stale_after: Duration) -> ApiResult<Vec<(i64, i64)>> {
    let due: Vec<Rollout> = {
        let mut s = c.prepare(&format!("SELECT {COLS} FROM rollouts WHERE state IN ('scheduled', 'running')"))?;
        s.query_map([], from_row)?.collect::<rusqlite::Result<_>>()?
    };
    let t = now();
    let mut woken = Vec::new();
    for mut r in due {
        // Each rollout in its own savepoint: one that cannot move does not hold the others back.
        c.execute_batch("SAVEPOINT rollout_tick")?;
        match tick_one(c, &mut r, &t, stale_after) {
            Ok(wake) => {
                c.execute_batch("RELEASE rollout_tick")?;
                if wake {
                    woken.push((r.app, r.env));
                }
            }
            Err(e) => {
                c.execute_batch("ROLLBACK TO rollout_tick; RELEASE rollout_tick")?;
                tracing::warn!(rollout = r.id, error = %e.message, "rollout clock");
            }
        }
    }
    Ok(woken)
}

/// One rollout's move; true if which instances should run the new version changed.
fn tick_one(c: &Connection, r: &mut Rollout, t: &str, stale_after: Duration) -> ApiResult<bool> {
    if r.state == "scheduled" {
        if r.start_at.as_deref().is_some_and(|s| s <= t) {
            start(c, r, None)?;
            return Ok(true);
        }
        return Ok(false);
    }
    let n = counts(c, r, stale_after)?;
    let why = json!({"by": "policy", "health": health_json(&n)});
    match rollout::decide(&r.policy, r.step, held_seconds(r.step_started_at.as_deref()), n.health) {
        Decision::Wait => return Ok(false),
        Decision::Pause => pause(c, r, None, why)?,
        Decision::Advance => advance(c, r, None, why)?,
        Decision::Complete => complete(c, r, None, why)?,
        Decision::Rollback => end(c, r, None, "rolled_back", why)?,
    }
    // A pause keeps every instance on what it was told.
    Ok(r.state != "paused")
}

/// The server task that moves rollouts: starts scheduled ones, advances healthy steps, stops
/// unhealthy ones. Its decisions depend only on stored state, so a restart loses nothing.
pub async fn clock(st: AppState) {
    let mut every = tokio::time::interval(st.settings.rollout_tick);
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        every.tick().await;
        // Most of the time nothing is due: look before taking the write lock.
        let due = st
            .db
            .call(|c| {
                c.query_row("SELECT EXISTS (SELECT 1 FROM rollouts WHERE state IN ('scheduled', 'running'))", [], |r| r.get::<_, bool>(0))
            })
            .await;
        if !matches!(due, Ok(true)) {
            continue;
        }
        let stale = st.settings.stale_after;
        match st.db.write(move |c| tick(c, stale)).await {
            Ok(woken) => {
                for (app, env) in woken {
                    st.notify.bump(app, env);
                }
            }
            Err(e) => tracing::warn!(error = %e.message, "rollout clock"),
        }
    }
}

fn status(c: &Connection, r: &Rollout, stale_after: Duration) -> ApiResult<Value> {
    let (seq, base_seq, restored_seq, created_by, approved_by, created_at, updated_at, ended_at, message): (
        i64,
        i64,
        Option<i64>,
        String,
        Option<String>,
        String,
        String,
        Option<String>,
        String,
    ) = c.query_row(
        "SELECT v.seq, b.seq, rv.seq, r.created_by, r.approved_by, r.created_at, r.updated_at, r.ended_at, r.message
         FROM rollouts r JOIN versions v ON v.id = r.version_id JOIN versions b ON b.id = r.baseline_version_id
         LEFT JOIN versions rv ON rv.id = r.restored_version_id WHERE r.id = ?1",
        [r.id],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?, row.get(6)?, row.get(7)?, row.get(8)?)),
    )?;
    let (health, next) = if ended_at.is_some() {
        // The fleet has moved on since: show how it stood when the rollout ended.
        let last: Option<String> = c
            .query_row("SELECT detail FROM rollout_events WHERE rollout_id = ?1 ORDER BY id DESC LIMIT 1", [r.id], |row| row.get(0))
            .optional()?;
        let health = last.and_then(|d| serde_json::from_str::<Value>(&d).ok()).map_or(Value::Null, |d| d["health"].clone());
        (health, None)
    } else {
        let n = counts(c, r, stale_after)?;
        let held = held_seconds(r.step_started_at.as_deref());
        let next = (r.state == "running").then(|| {
            json!({
                "decision": rollout::decide(&r.policy, r.step, held, n.health),
                "hold_remaining_seconds": r.policy.hold_seconds.saturating_sub(held),
            })
        });
        (health_json(&n), next)
    };
    Ok(json!({
        "id": r.id,
        "state": r.state,
        "message": message,
        "version": {"id": r.version_id, "seq": seq},
        "baseline": {"id": r.baseline, "seq": base_seq},
        "restored_seq": restored_seq,
        "step": r.step,
        "percent": r.percent(),
        "steps": r.policy.steps,
        "policy": r.policy,
        "selector": r.selector,
        "start_at": r.start_at,
        "step_started_at": r.step_started_at,
        "created_by": created_by,
        "approved_by": approved_by,
        "created_at": created_at,
        "updated_at": updated_at,
        "ended_at": ended_at,
        "health": health,
        "next": next,
    }))
}

fn load(c: &Connection, id: i64, app: i64, env: i64) -> ApiResult<Rollout> {
    c.query_row(
        &format!("SELECT {COLS} FROM rollouts WHERE id = ?1 AND application_id = ?2 AND environment_id = ?3"),
        params![id, app, env],
        from_row,
    )
    .optional()?
    .ok_or_else(|| ApiError::not_found(&format!("rollout {id}")))
}

fn default_steps() -> Vec<u32> {
    vec![5, 25, 50, 100]
}
fn default_hold() -> u64 {
    300
}
fn default_ratio() -> f64 {
    0.05
}
fn default_min_confirmed() -> u32 {
    1
}
fn default_on_failure() -> OnFailure {
    OnFailure::Rollback
}

#[derive(Deserialize)]
struct CreateBody {
    #[serde(flatten)]
    doc: DocInput,
    schema_version: Option<i64>,
    message: String,
    /// Compare-and-swap on the baseline, as for publishing.
    expected_seq: Option<i64>,
    #[serde(default)]
    force: bool,
    #[serde(default = "default_steps")]
    steps: Vec<u32>,
    #[serde(default = "default_hold")]
    hold_seconds: u64,
    #[serde(default = "default_ratio")]
    max_failure_ratio: f64,
    #[serde(default = "default_min_confirmed")]
    min_confirmed: u32,
    #[serde(default = "default_on_failure")]
    on_failure: OnFailure,
    #[serde(default)]
    selector: BTreeMap<String, String>,
    /// RFC 3339; omitted or past: start now.
    start_at: Option<String>,
}

async fn create(
    State(st): State<AppState>,
    user: User,
    Path((p, a, e)): Path<(String, String, String)>,
    Json(b): Json<CreateBody>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    api::check_text("message", &b.message, 2000)?;
    if b.selector.len() > 32 || b.selector.iter().any(|(k, v)| k.is_empty() || k.len() > 128 || v.len() > 128) {
        return Err(ApiError::invalid("selector: at most 32 labels, keys 1..128 and values up to 128 bytes"));
    }
    let start_at = match &b.start_at {
        None => None,
        Some(s) => Some(s.parse::<jiff::Timestamp>().map_err(|_| ApiError::invalid("start_at must be an RFC 3339 time"))?),
    };
    let policy = Policy {
        steps: b.steps.clone(),
        hold_seconds: b.hold_seconds,
        max_failure_ratio: b.max_failure_ratio,
        min_confirmed: b.min_confirmed,
        on_failure: b.on_failure,
    };
    policy.check().map_err(ApiError::invalid)?;
    let stale = st.settings.stale_after;
    let (v, app, env, live) = st
        .db
        .write(move |c| -> ApiResult<(Value, i64, i64, bool)> {
            let s = api::scope(c, &user, &p, &a, &e, Role::Viewer)?;
            if s.role < Role::Maintainer {
                return Err(ApiError::forbidden("starting a rollout needs the maintainer role"));
            }
            require_none_open(c, s.app, s.env)?;
            let doc = api::parse_input(&b.doc)?;
            let (schema_row, n, schema) = api::load_schema(c, s.app, b.schema_version)?;
            let report = schema.validate(&doc.value);
            if !report.is_valid() {
                return Err(ApiError::invalid(format!("the document does not satisfy schema version {n}"))
                    .with_details(json!({"schema_version": n, "report": report})));
            }
            let base = api::head(c, s.app, s.env)?.ok_or_else(|| {
                ApiError::conflict("no_baseline", "a rollout starts from the current version; publish the first version directly")
            })?;
            api::check_expected(&Some(base.clone()), b.expected_seq)?;
            if base.hash == doc.hash && base.schema_version_id == schema_row {
                return Err(ApiError::conflict("unchanged", "identical to the current version; nothing to roll out"));
            }
            let checks = api::consumer_checks(c, s.app, s.env, &doc.value, stale)?;
            let forced = api::require_compatible(&checks, b.force)?;
            let warnings = serde_json::to_value(&report.warnings).expect("serializes");
            let vid = api::add_version(c, s.app, s.env, &doc, schema_row, Some(&base), None, None, &user.actor(), &b.message, &warnings)?;
            let later = start_at.filter(|t| *t > jiff::Timestamp::now());
            let state = if s.protected {
                "pending_approval"
            } else if later.is_some() {
                "scheduled"
            } else {
                "running"
            };
            let t = now();
            c.execute(
                "INSERT INTO rollouts (application_id, environment_id, version_id, baseline_version_id, policy, selector, state, step,
                   step_started_at, start_at, message, created_by, created_by_user, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, ?8, ?9, ?10, ?11, ?12, ?13, ?13)",
                params![
                    s.app,
                    s.env,
                    vid,
                    base.id,
                    serde_json::to_string(&policy).expect("serializes"),
                    serde_json::to_string(&b.selector).expect("serializes"),
                    state,
                    (state == "running").then_some(&t),
                    start_at.map(ts),
                    b.message,
                    user.actor(),
                    user.id,
                    t,
                ],
            )?;
            let r = load(c, c.last_insert_rowid(), s.app, s.env)?;
            let seq: i64 = c.query_row("SELECT seq FROM versions WHERE id = ?1", [vid], |row| row.get(0))?;
            record(c, &r, Some(&user.actor()), "created", json!({"version_seq": seq, "forced_incompatible": forced}))?;
            if state == "running" {
                record(c, &r, Some(&user.actor()), "started", json!({}))?;
            }
            let mut v = status(c, &r, stale)?;
            v["consumer_checks"] = json!(checks);
            Ok((v, s.app, s.env, state == "running"))
        })
        .await?;
    if live {
        st.notify.bump(app, env);
    }
    Ok((StatusCode::CREATED, Json(v)))
}

async fn list(State(st): State<AppState>, user: User, Path((p, a, e)): Path<(String, String, String)>) -> ApiResult<Json<Value>> {
    let stale = st.settings.stale_after;
    let v = st
        .db
        .call(move |c| -> ApiResult<Value> {
            let s = api::scope(c, &user, &p, &a, &e, Role::Viewer)?;
            let rows: Vec<Rollout> = {
                let mut q = c.prepare(&format!(
                    "SELECT {COLS} FROM rollouts WHERE application_id = ?1 AND environment_id = ?2 ORDER BY id DESC LIMIT 50"
                ))?;
                q.query_map(params![s.app, s.env], from_row)?.collect::<rusqlite::Result<_>>()?
            };
            let rollouts = rows.iter().map(|r| status(c, r, stale)).collect::<ApiResult<Vec<_>>>()?;
            Ok(json!({ "rollouts": rollouts }))
        })
        .await?;
    Ok(Json(v))
}

async fn show(State(st): State<AppState>, user: User, Path((p, a, e, id)): Path<(String, String, String, i64)>) -> ApiResult<Json<Value>> {
    let stale = st.settings.stale_after;
    let v = st
        .db
        .call(move |c| -> ApiResult<Value> {
            let s = api::scope(c, &user, &p, &a, &e, Role::Viewer)?;
            let r = load(c, id, s.app, s.env)?;
            let mut v = status(c, &r, stale)?;
            let mut q =
                c.prepare("SELECT at, actor, action, step, percent, detail FROM rollout_events WHERE rollout_id = ?1 ORDER BY id")?;
            let events = q
                .query_map([id], |row| {
                    let detail: String = row.get(5)?;
                    Ok(json!({
                        "at": row.get::<_, String>(0)?,
                        "actor": row.get::<_, Option<String>>(1)?,
                        "action": row.get::<_, String>(2)?,
                        "step": row.get::<_, i64>(3)?,
                        "percent": row.get::<_, i64>(4)?,
                        "detail": serde_json::from_str::<Value>(&detail).unwrap_or(Value::Null),
                    }))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            v["events"] = json!(events);
            Ok(v)
        })
        .await?;
    Ok(Json(v))
}

fn expect_state(r: &Rollout, allowed: &[&str], action: &str) -> ApiResult<()> {
    if allowed.contains(&r.state.as_str()) {
        Ok(())
    } else {
        Err(ApiError::conflict("wrong_state", format!("rollout #{} is {}; it cannot {action}", r.id, r.state))
            .with_details(json!({"state": r.state})))
    }
}

/// approve | pause | resume | advance | abort. Going forward needs authority; stopping is always cheap.
async fn act(
    State(st): State<AppState>,
    user: User,
    Path((p, a, e, id, action)): Path<(String, String, String, i64, String)>,
) -> ApiResult<Json<Value>> {
    let stale = st.settings.stale_after;
    let (v, app, env, wake) = st
        .db
        .write(move |c| -> ApiResult<(Value, i64, i64, bool)> {
            let s = api::scope(c, &user, &p, &a, &e, Role::Viewer)?;
            let mut r = load(c, id, s.app, s.env)?;
            let actor = user.actor();
            let need = |min: Role, what: &str| -> ApiResult<()> {
                if s.role < min {
                    return Err(ApiError::forbidden(format!("{what} a rollout here needs the {} role", min.as_str())));
                }
                Ok(())
            };
            let forward = if s.protected { Role::Approver } else { Role::Maintainer };
            let why = json!({"by": "hand", "health": health_json(&counts(c, &r, stale)?)});
            let wake = match action.as_str() {
                "approve" => {
                    need(Role::Approver, "approving")?;
                    expect_state(&r, &["pending_approval"], "be approved")?;
                    if user.id == r.created_by_user {
                        return Err(ApiError::forbidden("a rollout is approved by someone other than the person who created it"));
                    }
                    c.execute("UPDATE rollouts SET approved_by = ?2, updated_at = ?3 WHERE id = ?1", params![r.id, actor, now()])?;
                    record(c, &r, Some(&actor), "approved", json!({}))?;
                    let later = r.start_at.as_deref().is_some_and(|t| t > now().as_str());
                    if later {
                        c.execute("UPDATE rollouts SET state = 'scheduled', updated_at = ?2 WHERE id = ?1", params![r.id, now()])?;
                        r.state = "scheduled".into();
                        false
                    } else {
                        start(c, &mut r, Some(&actor))?;
                        true
                    }
                }
                "pause" => {
                    need(Role::Maintainer, "pausing")?;
                    expect_state(&r, &["running"], "be paused")?;
                    pause(c, &mut r, Some(&actor), why)?;
                    false
                }
                "resume" => {
                    need(forward, "resuming")?;
                    expect_state(&r, &["paused"], "be resumed")?;
                    // The hold starts again: the step is judged on what happens from now.
                    let t = now();
                    c.execute(
                        "UPDATE rollouts SET state = 'running', step_started_at = ?2, updated_at = ?2 WHERE id = ?1",
                        params![r.id, t],
                    )?;
                    (r.state, r.step_started_at) = ("running".into(), Some(t));
                    record(c, &r, Some(&actor), "resumed", why)?;
                    true
                }
                "advance" => {
                    need(forward, "advancing")?;
                    expect_state(&r, &LIVE, "advance")?;
                    advance(c, &mut r, Some(&actor), why)?;
                    true
                }
                "abort" => {
                    need(Role::Maintainer, "aborting")?;
                    expect_state(&r, &["pending_approval", "scheduled", "running", "paused"], "be aborted")?;
                    let was_live = r.live();
                    end(c, &mut r, Some(&actor), "aborted", why)?;
                    was_live
                }
                _ => return Err(ApiError::not_found(&format!("rollout action {action}"))),
            };
            Ok((status(c, &r, stale)?, s.app, s.env, wake))
        })
        .await?;
    if wake {
        st.notify.bump(app, env);
    }
    Ok(Json(v))
}
