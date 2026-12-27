//! The SDK against a real server.

use serde_json::{Value, json};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tallyset_sdk::{FileSecrets, Handler, Options, Source, State, Watcher};
use tallyset_server::{AppState, Db, Settings, admin};

struct Server {
    base: String,
    admin: String,
    rt: Option<tokio::runtime::Runtime>,
    _dir: tempfile::TempDir,
}

impl Server {
    fn start() -> Server {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(dir.path()).unwrap();
        admin::bootstrap(&db, "admin", "correct horse battery staple").unwrap();
        let admin = admin::issue_token(&db, "admin", "t").unwrap();
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().worker_threads(2).build().unwrap();
        let listener = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let state = AppState::new(db, Settings { rollout_tick: Duration::from_millis(50), ..Settings::default() });
        rt.spawn(tallyset_server::rollout::clock(state.clone()));
        let app = tallyset_server::router(state, None);
        rt.spawn(async move { axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>()).await.unwrap() });
        let s = Server { base, admin, rt: Some(rt), _dir: dir };
        s.call("POST", "/api/v1/projects", json!({"slug": "p"}));
        s.call("POST", "/api/v1/projects/p/apps", json!({"slug": "web"}));
        let schema =
            json!({"type": "object", "properties": {"port": {"type": "integer"}, "pw": {"type": "string", "x-tallyset-secret": true}}});
        s.call("POST", "/api/v1/projects/p/apps/web/schemas", json!({"schema": schema, "message": "s"}));
        s
    }

    fn call(&self, method: &str, path: &str, body: Value) -> Value {
        let agent: ureq::Agent = ureq::Agent::config_builder().http_status_as_error(false).build().into();
        let req = ureq::http::Request::builder()
            .method(method)
            .uri(format!("{}{path}", self.base))
            .header("authorization", format!("Bearer {}", self.admin))
            .header("content-type", "application/json")
            .body(body.to_string())
            .unwrap();
        let mut res = agent.run(req).unwrap();
        let status = res.status().as_u16();
        let v: Value = serde_json::from_str(&res.body_mut().read_to_string().unwrap()).unwrap_or(Value::Null);
        assert!(status < 300, "{method} {path}: {status} {v}");
        v
    }

    fn token(&self) -> String {
        self.call("POST", "/api/v1/projects/p/apps/web/envs/development/tokens", json!({"name": "t"}))["token"]
            .as_str()
            .unwrap()
            .to_string()
    }

    fn publish(&self, doc: Value) -> i64 {
        self.call("POST", "/api/v1/projects/p/apps/web/envs/development/versions", json!({"content": doc.to_string(), "message": "m"}))["seq"].as_i64().unwrap()
    }

    fn consumer(&self, instance: &str) -> Value {
        let list = self.call("GET", "/api/v1/projects/p/apps/web/envs/development/consumers", Value::Null);
        list["consumers"].as_array().unwrap().iter().find(|c| c["instance_id"] == instance).cloned().unwrap_or(Value::Null)
    }

    fn kill(&mut self) {
        self.rt.take().unwrap().shutdown_timeout(Duration::from_secs(1));
    }

    /// Start again on the same address and data directory (state from before is kept).
    fn restart(&mut self) {
        let db = Db::open(self._dir.path()).unwrap();
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().worker_threads(2).build().unwrap();
        let addr: SocketAddr = self.base.trim_start_matches("http://").parse().unwrap();
        let listener = rt.block_on(tokio::net::TcpListener::bind(addr)).unwrap();
        let app = tallyset_server::router(AppState::new(db, Settings::default()), None);
        rt.spawn(async move { axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>()).await.unwrap() });
        self.rt = Some(rt);
    }
}

fn eventually(what: &str, mut f: impl FnMut() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(start.elapsed() < Duration::from_secs(20), "timed out waiting for: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn opts(s: &Server, token: &str, instance: &str) -> Options {
    let mut o = Options::new(&s.base, token, instance);
    o.wait = Duration::from_secs(2);
    o.max_backoff = Duration::from_millis(500);
    o
}

#[derive(Clone, Default)]
struct Recorder {
    applied: Arc<Mutex<Vec<Value>>>,
    reject_port: Option<i64>,
    unhealthy_port: Option<i64>,
}

impl Handler for Recorder {
    fn apply(&mut self, doc: &Value) -> Result<(), String> {
        if doc["port"].as_i64() == self.reject_port {
            return Err("port not allowed here".into());
        }
        self.applied.lock().unwrap().push(doc.clone());
        Ok(())
    }
    fn confirm(&mut self, doc: &Value) -> Result<(), String> {
        if doc["port"].as_i64() == self.unhealthy_port { Err("health check failed".into()) } else { Ok(()) }
    }
}

#[test]
fn applies_confirms_and_follows_new_versions() {
    let s = Server::start();
    let tok = s.token();
    s.publish(json!({"port": 1}));
    let rec = Recorder::default();
    let w = Watcher::start(opts(&s, &tok, "a"), rec.clone());
    eventually("v1 confirmed", || s.consumer("a")["head_state"] == "confirmed");
    s.publish(json!({"port": 2}));
    eventually("v2 confirmed", || s.consumer("a")["head_state"] == "confirmed" && s.consumer("a")["running_seq"] == 2);
    assert_eq!(*rec.applied.lock().unwrap(), vec![json!({"port": 1}), json!({"port": 2})]);
    let st = w.status();
    assert_eq!(st.running.as_ref().unwrap().1, 2);
    assert_eq!(st.running.as_ref().unwrap().3, Source::Server);
    w.stop();
}

#[test]
fn rejection_and_failed_health_check_are_reported_and_reverted() {
    let s = Server::start();
    let tok = s.token();
    s.publish(json!({"port": 1}));
    let rec = Recorder { reject_port: Some(2), unhealthy_port: Some(3), ..Default::default() };
    let w = Watcher::start(opts(&s, &tok, "a"), rec.clone());
    eventually("v1 confirmed", || s.consumer("a")["head_state"] == "confirmed");
    s.publish(json!({"port": 2}));
    eventually("v2 rejected", || s.consumer("a")["head_state"] == "rejected");
    assert_eq!(s.consumer("a")["head_reason"], "port not allowed here");
    assert_eq!(s.consumer("a")["running_seq"], 1);
    s.publish(json!({"port": 3}));
    eventually("v3 failed", || s.consumer("a")["head_state"] == "failed");
    // Failed after applying: the SDK put port 1 back.
    eventually("revert applied", || rec.applied.lock().unwrap().last() == Some(&json!({"port": 1})));
    assert_eq!(s.consumer("a")["running_seq"], 1);
    assert_eq!(w.status().last.unwrap().1, State::Failed);
    w.stop();
}

#[test]
fn a_canary_rollout_that_is_rejected_rolls_everyone_back() {
    let s = Server::start();
    let tok = s.token();
    s.publish(json!({"port": 1}));
    let canary = Recorder { reject_port: Some(2), ..Default::default() };
    let rest = Recorder::default();
    let mut o = opts(&s, &tok, "canary");
    o.labels.insert("ring".into(), "canary".into());
    let wc = Watcher::start(o, canary.clone());
    let wr = Watcher::start(opts(&s, &tok, "rest"), rest.clone());
    eventually("both on #1", || s.consumer("canary")["head_state"] == "confirmed" && s.consumer("rest")["head_state"] == "confirmed");

    let path = "/api/v1/projects/p/apps/web/envs/development/rollouts";
    let body = json!({"content": json!({"port": 2}).to_string(), "message": "canary", "steps": [100], "hold_seconds": 0,
        "max_failure_ratio": 0.0, "selector": {"ring": "canary"}});
    let id = s.call("POST", path, body)["id"].as_i64().unwrap();
    // Only the canary is told #2; it refuses it, and the policy rolls back: #1's content again, as #3, for everyone.
    eventually("rolled back", || s.call("GET", &format!("{path}/{id}"), Value::Null)["state"] == "rolled_back");
    for who in ["canary", "rest"] {
        eventually("on #3", || s.consumer(who)["running_seq"] == 3 && s.consumer(who)["head_state"] == "confirmed");
    }
    let events = s.call("GET", &format!("{path}/{id}"), Value::Null)["events"].clone();
    assert_eq!(events.as_array().unwrap().last().unwrap()["action"], "rolled_back");
    // #3 has #1's content, so neither applies anything again; neither ever ran port 2.
    assert_eq!(*canary.applied.lock().unwrap(), vec![json!({"port": 1})]);
    assert_eq!(*rest.applied.lock().unwrap(), vec![json!({"port": 1})]);
    wc.stop();
    wr.stop();
}

#[test]
fn secrets_resolve_locally_and_never_reach_the_cache() {
    let s = Server::start();
    let tok = s.token();
    let secrets = tempfile::tempdir().unwrap();
    std::fs::write(secrets.path().join("db"), "CANARY-hunter2-Zx").unwrap();
    let cache = tempfile::tempdir().unwrap();
    s.publish(json!({"port": 1, "pw": "secret://file/db"}));
    let rec = Recorder::default();
    let mut o = opts(&s, &tok, "a");
    o.secrets = vec![Box::new(FileSecrets(secrets.path().to_path_buf()))];
    o.cache_dir = Some(cache.path().to_path_buf());
    let w = Watcher::start(o, rec.clone());
    eventually("confirmed", || s.consumer("a")["head_state"] == "confirmed");
    assert_eq!(rec.applied.lock().unwrap()[0]["pw"], "CANARY-hunter2-Zx");
    for f in std::fs::read_dir(cache.path()).unwrap() {
        let text = std::fs::read_to_string(f.unwrap().path()).unwrap();
        assert!(!text.contains("CANARY") && text.contains("secret://file/db"), "{text}");
    }
    w.stop();

    // An unresolvable reference rejects the version, naming the provider, not a value.
    s.publish(json!({"port": 2, "pw": "secret://vault/x"}));
    let w = Watcher::start(opts(&s, &tok, "b"), Recorder::default());
    eventually("rejected", || s.consumer("b")["head_state"] == "rejected");
    assert!(s.consumer("b")["head_reason"].as_str().unwrap().contains("vault"));
    w.stop();
}

#[test]
fn starts_from_cache_when_the_server_is_down_and_catches_up() {
    let mut s = Server::start();
    let tok = s.token();
    let cache = tempfile::tempdir().unwrap();
    s.publish(json!({"port": 1}));
    let mut o = opts(&s, &tok, "a");
    o.cache_dir = Some(cache.path().to_path_buf());
    let w = Watcher::start(o, Recorder::default());
    eventually("confirmed", || s.consumer("a")["head_state"] == "confirmed");
    w.stop();
    let base = s.base.clone();
    s.kill();

    // Server gone: the cached version is applied synchronously at start.
    let rec = Recorder::default();
    let mut o = Options::new(&base, &tok, "a");
    o.cache_dir = Some(cache.path().to_path_buf());
    o.max_backoff = Duration::from_millis(200);
    let w = Watcher::start(o, rec.clone());
    assert_eq!(*rec.applied.lock().unwrap(), vec![json!({"port": 1})]);
    assert_eq!(w.status().running.unwrap().3, Source::Cache);
    eventually("error recorded", || w.status().last_error.is_some());
    assert!(!w.status().connected);
    w.stop();
}

#[test]
fn survives_a_server_restart_mid_rollout_and_converges() {
    let mut s = Server::start();
    let tok = s.token();
    s.publish(json!({"port": 1}));
    let rec = Recorder::default();
    let w = Watcher::start(opts(&s, &tok, "a"), rec.clone());
    eventually("v1 confirmed", || s.consumer("a")["head_state"] == "confirmed");
    // The server goes away while the watcher is long-polling.
    s.kill();
    eventually("disconnect noticed", || !w.status().connected);
    s.restart();
    // Several versions are published while the watcher may still be backing off.
    for p in 2..=4 {
        s.publish(json!({"port": p}));
    }
    eventually("converged on v4", || s.consumer("a")["running_seq"] == 4 && s.consumer("a")["head_state"] == "confirmed");
    // Level-triggered: it jumps to the newest version; intermediate ones may be skipped.
    assert_eq!(rec.applied.lock().unwrap().last(), Some(&json!({"port": 4})));
    assert!(w.status().connected);
    w.stop();
}
