//! Distribution plane: `/dist/v1`, used by running applications with a consumer token.
//!
//! Level-triggered (ADR-003): the consumer says what it has, the server answers with what it
//! should have. A missed notification costs one poll interval, never correctness.

use crate::AppState;
use crate::api::{audit, head};
use crate::auth::Consumer;
use crate::db::now;
use crate::error::{ApiError, ApiResult};
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::atomic::Ordering;
use std::time::Duration;
use tallyset_core::adoption::{AdoptionState, Outcome, transition};
use tallyset_core::protocol::{self, Desired, RegisterRequest, RegisterResponse, Report, ReportResponse};

pub fn router() -> Router<AppState> {
    Router::new().route("/register", post(register)).route("/desired", get(desired)).route("/report", post(report))
}

fn check_instance(id: &str) -> ApiResult<()> {
    if id.is_empty() || id.len() > 128 || id.chars().any(|c| c.is_control()) {
        return Err(ApiError::invalid("`instance_id` must be 1..128 printable characters"));
    }
    Ok(())
}

fn consumer_row(c: &Connection, who: &Consumer, instance: &str) -> ApiResult<i64> {
    c.query_row(
        "SELECT id FROM consumers WHERE application_id = ?1 AND environment_id = ?2 AND instance_id = ?3",
        params![who.application_id, who.environment_id, instance],
        |r| r.get(0),
    )
    .optional()?
    .ok_or_else(|| ApiError::conflict("not_registered", "register this instance first (POST /dist/v1/register)"))
}

async fn register(State(st): State<AppState>, who: Consumer, Json(b): Json<RegisterRequest>) -> ApiResult<Json<RegisterResponse>> {
    check_instance(&b.instance_id)?;
    if b.labels.len() > 32
        || b.labels.iter().any(|(k, v)| k.is_empty() || k.len() > 128 || v.len() > 128 || format!("{k}{v}").chars().any(char::is_control))
    {
        return Err(ApiError::invalid("at most 32 labels, keys 1..128 and values up to 128 bytes, without control characters"));
    }
    if b.app_version.as_ref().is_some_and(|v| v.len() > 128 || v.chars().any(char::is_control)) {
        return Err(ApiError::invalid("`app_version` is at most 128 bytes"));
    }
    let (stale_after, max_instances) = (st.settings.stale_after, st.settings.max_instances);
    let resp = st
        .db
        .write(move |c| -> ApiResult<RegisterResponse> {
            let labels = serde_json::to_string(&b.labels).expect("map serializes");
            let existing: Option<i64> = c
                .query_row(
                    "SELECT id FROM consumers WHERE application_id = ?1 AND environment_id = ?2 AND instance_id = ?3",
                    params![who.application_id, who.environment_id, b.instance_id],
                    |r| r.get(0),
                )
                .optional()?;
            let id = match existing {
                Some(id) => {
                    c.execute(
                        "UPDATE consumers SET app_version = ?1, schema_version = ?2, labels = ?3, last_seen = ?4 WHERE id = ?5",
                        params![b.app_version, b.schema_version, labels, now(), id],
                    )?;
                    id
                }
                None => {
                    // A consumer token cannot flood an environment with invented instances.
                    let live: u32 = c.query_row(
                        "SELECT COUNT(*) FROM consumers WHERE application_id = ?1 AND environment_id = ?2 AND last_seen >= ?3",
                        params![who.application_id, who.environment_id, crate::db::ago(stale_after)],
                        |r| r.get(0),
                    )?;
                    if live >= max_instances {
                        return Err(ApiError::conflict(
                            "instance_limit",
                            format!("this environment already has {live} live instances, the limit (serve --max-instances)"),
                        ));
                    }
                    c.execute(
                        "INSERT INTO consumers (application_id, environment_id, instance_id, app_version, schema_version, labels, first_seen, last_seen)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
                        params![who.application_id, who.environment_id, b.instance_id, b.app_version, b.schema_version, labels, now()],
                    )?;
                    let id = c.last_insert_rowid();
                    let project: i64 = c.query_row("SELECT project_id FROM applications WHERE id = ?1", [who.application_id], |r| r.get(0))?;
                    audit(
                        c,
                        &format!("consumer-token:{}", who.token_id),
                        "consumer.registered",
                        Some(project),
                        &format!("consumer:{id}"),
                        json!({"instance_id": b.instance_id, "app_version": b.app_version}),
                    )?;
                    id
                }
            };
            let (application, environment): (String, String) = c.query_row(
                "SELECT a.slug, e.slug FROM applications a, environments e WHERE a.id = ?1 AND e.id = ?2",
                params![who.application_id, who.environment_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            Ok(RegisterResponse { consumer_id: id, application, environment })
        })
        .await?;
    Ok(Json(resp))
}

#[derive(Deserialize)]
struct DesiredQuery {
    instance: String,
    /// The version id the consumer holds now, if any. A rollback is a new id with old content: it is delivered, and the SDK skips re-applying identical bytes.
    have: Option<i64>,
    /// Long-poll seconds (0..=60).
    wait: Option<u64>,
}

fn load_desired(c: &Connection, who: &Consumer, instance: &str) -> ApiResult<Option<Desired>> {
    let cid = consumer_row(c, who, instance)?;
    // Every few seconds is precise enough for staleness and saves a disk sync on most polls.
    c.execute(
        "UPDATE consumers SET last_seen = ?1 WHERE id = ?2 AND last_seen < ?3",
        params![now(), cid, crate::db::ago(Duration::from_secs(5))],
    )?;
    let Some(h) = head(c, who.application_id, who.environment_id)? else { return Ok(None) };
    // During a rollout, selected instances are told the new version; everyone else, the head.
    let id = crate::rollout::assigned(c, who.application_id, who.environment_id, cid, instance)?.unwrap_or(h.id);
    let (seq, content_hash, content, schema_version): (i64, String, String, i64) = c.query_row(
        "SELECT v.seq, v.content_hash, v.content, s.version FROM versions v JOIN schema_versions s ON s.id = v.schema_version_id WHERE v.id = ?1",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    let document: Value = serde_json::from_str(&content).map_err(|_| ApiError::invalid("stored version is not JSON"))?;
    Ok(Some(Desired { version_id: id, seq, content_hash, schema_version, document }))
}

async fn desired(State(st): State<AppState>, who: Consumer, Query(q): Query<DesiredQuery>) -> ApiResult<Response> {
    check_instance(&q.instance)?;
    let wait = Duration::from_secs(q.wait.unwrap_or(0).min(protocol::MAX_WAIT_SECONDS));
    let deadline = tokio::time::Instant::now() + wait;
    // Subscribe before reading, so a publish between the read and the wait is not missed.
    let mut rx = st.notify.subscribe(who.application_id, who.environment_id);
    loop {
        rx.borrow_and_update();
        let (w, inst) = (who.clone(), q.instance.clone());
        let d = st.db.call(move |c| load_desired(c, &w, &inst)).await?;
        if let Some(d) = d
            && q.have != Some(d.version_id)
        {
            st.metrics.deliveries.fetch_add(1, Ordering::Relaxed);
            return Ok(Json(d).into_response());
        }
        if tokio::time::timeout_at(deadline, rx.changed()).await.is_err() {
            return Ok(StatusCode::NO_CONTENT.into_response());
        }
    }
}

async fn report(State(st): State<AppState>, who: Consumer, Json(mut b): Json<Report>) -> ApiResult<Json<ReportResponse>> {
    check_instance(&b.instance_id)?;
    if let Some(r) = &mut b.reason {
        truncate(r, protocol::MAX_REASON_BYTES);
        r.retain(|c| !c.is_control() || c == '\n' || c == '\t');
    }
    let resp = st
        .db
        .write(move |c| -> ApiResult<ReportResponse> {
            let cid = consumer_row(c, &who, &b.instance_id)?;
            let (hash, seq): (String, i64) = c
                .query_row(
                    "SELECT content_hash, seq FROM versions WHERE id = ?1 AND application_id = ?2 AND environment_id = ?3",
                    params![b.version_id, who.application_id, who.environment_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?
                .ok_or_else(|| ApiError::not_found("version"))?;
            if hash != b.content_hash {
                return Err(ApiError::conflict("hash_mismatch", "the content hash does not match that version"));
            }
            let current: Option<String> = c
                .query_row("SELECT state FROM adoptions WHERE consumer_id = ?1 AND version_id = ?2", params![cid, b.version_id], |r| r.get(0))
                .optional()?;
            let current = current.as_deref().map(str::parse::<AdoptionState>).transpose().map_err(|_| ApiError::invalid("stored state is unknown"))?;
            let outcome = transition(current.unwrap_or(AdoptionState::Pending), b.state);
            let t = now();
            if outcome == Outcome::Recorded {
                let col = match b.state {
                    AdoptionState::Pending => None,
                    AdoptionState::Delivered => Some("delivered_at"),
                    AdoptionState::Applied => Some("applied_at"),
                    AdoptionState::Confirmed => Some("confirmed_at"),
                    AdoptionState::Rejected => Some("rejected_at"),
                    AdoptionState::Failed => Some("failed_at"),
                };
                c.execute(
                    "INSERT INTO adoptions (consumer_id, version_id, state, reason, updated_at) VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT (consumer_id, version_id) DO UPDATE SET state = excluded.state, reason = excluded.reason, updated_at = excluded.updated_at",
                    params![cid, b.version_id, b.state.as_str(), b.reason, t],
                )?;
                if let Some(col) = col {
                    // `col` is one of five fixed names above, never input.
                    c.execute(&format!("UPDATE adoptions SET {col} = ?1 WHERE consumer_id = ?2 AND version_id = ?3"), params![t, cid, b.version_id])?;
                }
                update_running(c, cid, b.version_id, seq, b.state)?;
            }
            c.execute(
                "INSERT INTO adoption_events (consumer_id, version_id, state, outcome, reason, at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![cid, b.version_id, b.state.as_str(), outcome_str(outcome), b.reason, t],
            )?;
            c.execute("UPDATE consumers SET last_seen = ?1 WHERE id = ?2", params![t, cid])?;
            let state: String = c
                .query_row("SELECT state FROM adoptions WHERE consumer_id = ?1 AND version_id = ?2", params![cid, b.version_id], |r| r.get(0))
                .optional()?
                .unwrap_or_else(|| "pending".into());
            Ok(ReportResponse { outcome, state: state.parse().unwrap_or(AdoptionState::Pending) })
        })
        .await?;
    st.metrics.reports.fetch_add(1, Ordering::Relaxed);
    Ok(Json(resp))
}

pub fn outcome_str(o: Outcome) -> &'static str {
    match o {
        Outcome::Recorded => "recorded",
        Outcome::Duplicate => "duplicate",
        Outcome::Ignored => "ignored",
    }
}

/// Keep `running_version_id` on the newest version the instance reports as running.
fn update_running(c: &Connection, cid: i64, version: i64, seq: i64, state: AdoptionState) -> rusqlite::Result<()> {
    let running: Option<(i64, i64)> = c
        .query_row("SELECT v.id, v.seq FROM consumers c JOIN versions v ON v.id = c.running_version_id WHERE c.id = ?1", [cid], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .optional()?;
    if state.is_running() {
        // An old version reported after a newer one does not move the pointer back.
        if running.is_none_or(|(_, rseq)| seq > rseq) {
            c.execute("UPDATE consumers SET running_version_id = ?1 WHERE id = ?2", params![version, cid])?;
        }
    } else if state == AdoptionState::Failed && running.is_some_and(|(rid, _)| rid == version) {
        // The version it ran failed: it is back on the newest other version it confirmed or applied.
        let prev: Option<i64> = c
            .query_row(
                "SELECT a.version_id FROM adoptions a JOIN versions v ON v.id = a.version_id
                 WHERE a.consumer_id = ?1 AND a.version_id <> ?2 AND a.state IN ('applied', 'confirmed') ORDER BY v.seq DESC LIMIT 1",
                params![cid, version],
                |r| r.get(0),
            )
            .optional()?;
        c.execute("UPDATE consumers SET running_version_id = ?1 WHERE id = ?2", params![prev, cid])?;
    }
    Ok(())
}

fn truncate(s: &mut String, max: usize) {
    if s.len() > max {
        let mut cut = max;
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        s.truncate(cut);
    }
}
