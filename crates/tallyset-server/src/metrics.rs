//! Health and Prometheus metrics.

use crate::AppState;
use crate::auth::User;
use crate::error::ApiResult;
use axum::Router;
use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::get;
use std::fmt::Write;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Default)]
pub struct Metrics {
    pub requests: AtomicU64,
    pub rate_limited: AtomicU64,
    pub publishes: AtomicU64,
    pub validations: AtomicU64,
    pub deliveries: AtomicU64,
    pub reports: AtomicU64,
}

pub fn router() -> Router<AppState> {
    Router::new().route("/healthz", get(|| async { "ok" })).route("/readyz", get(ready)).route("/metrics", get(metrics))
}

async fn ready(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.call(|c| c.query_row("SELECT 1", [], |r| r.get::<_, i64>(0))).await {
        Ok(_) => (StatusCode::OK, "ready"),
        Err(_) => (StatusCode::SERVICE_UNAVAILABLE, "database unavailable"),
    }
}

/// Administrators only: the gauges name no projects, but counts are still operational data.
async fn metrics(State(st): State<AppState>, user: User) -> ApiResult<impl IntoResponse> {
    user.require_admin()?;
    let stale = st.settings.stale_after;
    let gauges = st
        .db
        .call(move |c| -> rusqlite::Result<(i64, i64, i64, Vec<(String, i64)>, Vec<(String, i64)>)> {
            let cutoff = crate::db::ago(stale);
            let consumers = c.query_row("SELECT COUNT(*) FROM consumers", [], |r| r.get(0))?;
            let stale = c.query_row("SELECT COUNT(*) FROM consumers WHERE last_seen < ?1", [cutoff], |r| r.get(0))?;
            let versions = c.query_row("SELECT COUNT(*) FROM versions", [], |r| r.get(0))?;
            // Adoption state of each consumer for its environment's head version.
            let mut s = c.prepare(
                "SELECT COALESCE(a.state, 'pending'), COUNT(*) FROM consumers c
                 JOIN heads h ON h.application_id = c.application_id AND h.environment_id = c.environment_id
                 LEFT JOIN adoptions a ON a.consumer_id = c.id AND a.version_id = h.version_id GROUP BY 1",
            )?;
            let by_state = s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
            let mut s = c.prepare("SELECT state, COUNT(*) FROM rollouts GROUP BY state")?;
            let rollouts = s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
            Ok((consumers, stale, versions, by_state, rollouts))
        })
        .await?;
    let m = &st.metrics;
    let mut out = String::new();
    for (name, help, v) in [
        ("tallyset_http_requests_total", "HTTP requests served", m.requests.load(Ordering::Relaxed)),
        ("tallyset_http_rate_limited_total", "Requests refused by the rate limit", m.rate_limited.load(Ordering::Relaxed)),
        ("tallyset_publishes_total", "Versions published or rolled back", m.publishes.load(Ordering::Relaxed)),
        ("tallyset_validations_total", "Validation requests", m.validations.load(Ordering::Relaxed)),
        ("tallyset_deliveries_total", "Desired versions delivered to consumers", m.deliveries.load(Ordering::Relaxed)),
        ("tallyset_reports_total", "Adoption reports received", m.reports.load(Ordering::Relaxed)),
    ] {
        let _ = writeln!(out, "# HELP {name} {help}\n# TYPE {name} counter\n{name} {v}");
    }
    let (consumers, stale, versions, by_state, rollouts) = gauges;
    let _ =
        writeln!(out, "# HELP tallyset_consumers Registered consumers\n# TYPE tallyset_consumers gauge\ntallyset_consumers {consumers}");
    let _ = writeln!(
        out,
        "# HELP tallyset_consumers_stale Consumers not seen within the stale window\n# TYPE tallyset_consumers_stale gauge\ntallyset_consumers_stale {stale}"
    );
    let _ = writeln!(out, "# HELP tallyset_versions Stored versions\n# TYPE tallyset_versions gauge\ntallyset_versions {versions}");
    let _ = writeln!(
        out,
        "# HELP tallyset_head_adoption Consumers by adoption state of their head version\n# TYPE tallyset_head_adoption gauge"
    );
    for (state, n) in by_state {
        let _ = writeln!(out, "tallyset_head_adoption{{state=\"{state}\"}} {n}");
    }
    let _ =
        writeln!(out, "# HELP tallyset_rollouts Rollouts by state (open ones, and how ended ones ended)\n# TYPE tallyset_rollouts gauge");
    for (state, n) in rollouts {
        let _ = writeln!(out, "tallyset_rollouts{{state=\"{state}\"}} {n}");
    }
    Ok(([(header::CONTENT_TYPE, "text/plain; version=0.0.4")], out))
}
