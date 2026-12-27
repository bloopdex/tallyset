//! Retention (ADR-009): prune per-instance adoption history older than a cutoff, and instances not
//! seen since. Versions, schemas, rollouts and the audit log are never pruned.

use crate::AppState;
use crate::api;
use crate::auth::User;
use crate::db::{ago, now};
use crate::error::{ApiError, ApiResult};
use axum::extract::State;
use axum::routing::post;
use axum::{Json, Router};
use rusqlite::{Connection, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;

/// Below this, pruning could remove instances an open rollout still counts (holds are at most 30 days).
pub const MIN_DAYS: u32 = 31;

pub fn router() -> Router<AppState> {
    Router::new().route("/admin/prune", post(prune))
}

#[derive(Deserialize)]
struct PruneBody {
    older_than_days: u32,
    #[serde(default)]
    dry_run: bool,
}

/// Instances last seen before the cutoff with no history after it (a report can land seconds after
/// the last-seen time is written).
const GONE: &str = "SELECT id FROM consumers c WHERE last_seen < ?1
     AND NOT EXISTS (SELECT 1 FROM adoption_events e WHERE e.consumer_id = c.id AND e.at >= ?1)";

fn run(c: &Connection, actor: &str, days: u32, dry_run: bool) -> ApiResult<Value> {
    let cutoff = ago(Duration::from_secs(u64::from(days) * 86_400));
    let events: i64 = c.query_row("SELECT COUNT(*) FROM adoption_events WHERE at < ?1", [&cutoff], |r| r.get(0))?;
    let consumers: i64 = c.query_row(&format!("SELECT COUNT(*) FROM ({GONE})"), [&cutoff], |r| r.get(0))?;
    let sessions: i64 = c.query_row("SELECT COUNT(*) FROM sessions WHERE expires_at < ?1", [now()], |r| r.get(0))?;
    let summary =
        json!({"cutoff": cutoff, "dry_run": dry_run, "adoption_events": events, "consumers": consumers, "expired_sessions": sessions});
    if dry_run {
        return Ok(summary);
    }
    // The run is recorded first: the database allows deleting adoption history only before a recorded cutoff.
    c.execute(
        "INSERT INTO retention_runs (at, actor, cutoff, adoption_events, consumers) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![now(), actor, cutoff, events, consumers],
    )?;
    c.execute("DELETE FROM adoption_events WHERE at < ?1", [&cutoff])?;
    c.execute(&format!("DELETE FROM adoptions WHERE consumer_id IN ({GONE})"), [&cutoff])?;
    c.execute(&format!("DELETE FROM consumers WHERE id IN ({GONE})"), [&cutoff])?;
    c.execute("DELETE FROM sessions WHERE expires_at < ?1", [now()])?;
    api::audit(c, actor, "retention.pruned", None, "server", summary.clone())?;
    Ok(summary)
}

async fn prune(State(st): State<AppState>, user: User, Json(b): Json<PruneBody>) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    if !(MIN_DAYS..=36_500).contains(&b.older_than_days) {
        return Err(ApiError::invalid(format!("older_than_days must be between {MIN_DAYS} and 36500")));
    }
    let actor = user.actor();
    let v = st.db.write(move |c| run(c, &actor, b.older_than_days, b.dry_run)).await?;
    Ok(Json(v))
}
