//! `tallyset doctor`: check a server, a token, an application's fleet and a data directory, and
//! say what to do about each problem.

use super::{Client, Fail, Output, R, s};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::time::Instant;

#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Status {
    Ok,
    Warn,
    Fail,
}

struct Checks(Vec<(Status, &'static str, String)>);

impl Checks {
    fn add(&mut self, status: Status, name: &'static str, detail: impl Into<String>) {
        self.0.push((status, name, detail.into()));
    }
}

pub struct Target {
    pub server: Option<String>,
    pub token: Option<String>,
    pub project: Option<String>,
    pub app: Option<String>,
    pub data: Option<PathBuf>,
}

pub fn run(out: Output, t: Target) -> R<()> {
    if t.server.is_none() && t.data.is_none() {
        return Err(Fail(2, "nothing to check: pass --server (or TALLYSET_SERVER) and/or --data".into()));
    }
    let mut c = Checks(Vec::new());
    if let Some(server) = &t.server {
        remote(&mut c, server, t.token.as_deref(), t.project.as_deref().zip(t.app.as_deref()));
    }
    if let Some(dir) = &t.data {
        local(&mut c, dir);
    }
    match out {
        Output::Json => {
            let checks: Vec<Value> =
                c.0.iter().map(|(st, name, detail)| json!({"check": name, "status": label(*st), "detail": detail})).collect();
            println!("{}", json!({ "checks": checks }));
        }
        Output::Text => {
            for (st, name, detail) in &c.0 {
                println!("{:<4} {name:<12} {detail}", label(*st).to_uppercase());
            }
        }
    }
    let failed = c.0.iter().filter(|x| x.0 == Status::Fail).count();
    if failed > 0 { Err(Fail(1, format!("{failed} check(s) failed"))) } else { Ok(()) }
}

fn label(s: Status) -> &'static str {
    match s {
        Status::Ok => "ok",
        Status::Warn => "warn",
        Status::Fail => "fail",
    }
}

fn remote(c: &mut Checks, server: &str, token: Option<&str>, app: Option<(&str, &str)>) {
    let client = match Client::new(Some(server.to_owned()), token.map(str::to_owned)) {
        Ok(x) => x,
        Err(Fail(_, e)) => return c.add(Status::Fail, "server", e),
    };
    if client.base.starts_with("https://") || super::is_loopback_url(&client.base) {
        c.add(Status::Ok, "transport", if client.base.starts_with("https://") { "HTTPS" } else { "loopback" });
    } else {
        c.add(Status::Warn, "transport", "plain HTTP to another host: tokens cross the network unencrypted; use HTTPS");
    }
    let started = Instant::now();
    match client.raw("GET", "/healthz", None, &[]) {
        Ok(_) => c.add(Status::Ok, "reachable", format!("{} answered in {} ms", client.base, started.elapsed().as_millis())),
        Err(Fail(_, e)) => {
            return c.add(Status::Fail, "reachable", format!("{e}; is the server running, and is the URL right?"));
        }
    }
    match client.raw("GET", "/readyz", None, &[]) {
        Ok(_) => c.add(Status::Ok, "database", "the server can read its database"),
        Err(Fail(_, e)) => c.add(Status::Fail, "database", format!("{e}; see the server's log")),
    }
    if token.is_none() {
        return c.add(Status::Warn, "token", "no token (--token or TALLYSET_TOKEN): authenticated checks skipped");
    }
    let info = match client.send("GET", "/api/v1/server", None) {
        Ok(v) => v,
        Err(Fail(5, _)) => return c.add(Status::Fail, "token", "the token was refused: expired, revoked, or not an API token (`tsp_…`)"),
        Err(Fail(_, e)) => return c.add(Status::Fail, "token", e),
    };
    let admin = if info["user"]["is_admin"] == true { ", administrator" } else { "" };
    c.add(Status::Ok, "token", format!("signed in as {}{admin}", s(&info["user"]["username"])));

    let ours = env!("CARGO_PKG_VERSION");
    let theirs = s(&info["version"]);
    if theirs.split('.').next() == ours.split('.').next() {
        c.add(Status::Ok, "version", format!("server {theirs}, CLI {ours}"));
    } else {
        c.add(Status::Warn, "version", format!("server {theirs}, CLI {ours}: use a CLI of the same major version"));
    }
    if let Ok(t) = s(&info["time"]).parse::<jiff::Timestamp>() {
        let skew = (jiff::Timestamp::now() - t).as_secs().abs();
        if skew > 30 {
            c.add(
                Status::Warn,
                "clock",
                format!("this machine's clock differs from the server's by {skew} s; token expiry and staleness depend on it"),
            );
        } else {
            c.add(Status::Ok, "clock", format!("within {skew} s of the server"));
        }
    }
    let Some((p, a)) = app else { return };
    let v = match client.send("GET", &format!("/api/v1/projects/{p}/apps/{a}"), None) {
        Ok(v) => v,
        Err(Fail(_, e)) => return c.add(Status::Fail, "application", format!("{p}/{a}: {e}")),
    };
    if v["latest_schema_version"].is_null() {
        c.add(Status::Warn, "schema", "no schema pushed yet: nothing can be published (`tallyset schema push`)");
    }
    for env in v["environments"].as_array().into_iter().flatten() {
        let name = s(&env["environment"]);
        let ad = &env["adoption"];
        let Some(seq) = ad["head_seq"].as_i64() else { continue };
        let n = |k: &str| ad["states"][k].as_i64().unwrap_or(0);
        let (total, stale) = (ad["consumers"].as_i64().unwrap_or(0), ad["stale"].as_i64().unwrap_or(0));
        let mut problems = Vec::new();
        if n("rejected") > 0 {
            problems.push(format!("{} rejected it", n("rejected")));
        }
        if n("failed") > 0 {
            problems.push(format!("{} failed their health check on it", n("failed")));
        }
        if stale > 0 {
            problems.push(format!("{stale} stale (not heard from recently)"));
        }
        let pending = n("pending") + n("delivered") + n("applied");
        if problems.is_empty() {
            let detail = if total == 0 {
                format!("#{seq}, no consumers")
            } else {
                format!(
                    "#{seq}: {} of {total} confirmed{}",
                    n("confirmed"),
                    if pending > 0 { format!(", {pending} in progress") } else { String::new() }
                )
            };
            c.add(Status::Ok, "fleet", format!("{name} {detail}"));
        } else {
            c.add(
                Status::Warn,
                "fleet",
                format!("{name} #{seq}: {}; see `tallyset consumers -e {name} --state rejected|failed|stale`", problems.join(", ")),
            );
        }
    }
}

fn local(c: &mut Checks, dir: &std::path::Path) {
    let db = dir.join("tallyset.db");
    if !db.exists() {
        return c.add(Status::Fail, "data", format!("{} does not exist; wrong --data?", db.display()));
    }
    match tallyset_server::db::verify(&db) {
        Ok(sum) => c.add(
            Status::Ok,
            "data",
            format!(
                "{}: integrity ok, schema {}, {} projects, {} versions, {} consumers",
                db.display(),
                sum.schema_version,
                sum.projects,
                sum.versions,
                sum.consumers
            ),
        ),
        Err(e) => c.add(Status::Fail, "data", format!("{e}; restore from a backup (`tallyset admin restore`)")),
    }
    match tallyset_server::db::lock(dir) {
        Ok(_) => c.add(Status::Ok, "data lock", "no server is using this directory"),
        Err(e) if e.0.contains("in use") => c.add(Status::Ok, "data lock", "a server is using this directory"),
        Err(e) => c.add(Status::Warn, "data lock", e.0),
    }
    let backups: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains(".pre-migration-") || n.contains(".before-restore-"))
        .collect();
    if !backups.is_empty() {
        c.add(
            Status::Ok,
            "old copies",
            format!("{} kept beside the database (delete when no longer needed): {}", backups.len(), backups.join(", ")),
        );
    }
}
