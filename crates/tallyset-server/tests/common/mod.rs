//! A real server on an ephemeral loopback port, driven over HTTP.

#![allow(dead_code)]

use serde_json::{Value, json};
use std::time::Duration;
use tallyset_server::{AppState, Db, Settings, admin};

pub struct Server {
    pub base: String,
    pub admin: String,
    pub dir: tempfile::TempDir,
    _rt: tokio::runtime::Runtime,
}

pub struct Resp {
    pub status: u16,
    pub body: Value,
    pub text: String,
    pub headers: Vec<(String, String)>,
}

impl Resp {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder().http_status_as_error(false).timeout_global(Some(Duration::from_secs(90))).build().into()
}

pub const PASSWORD: &str = "correct horse battery staple";

impl Server {
    pub fn start() -> Server {
        Self::start_with(Settings::default())
    }

    pub fn start_with(settings: Settings) -> Server {
        Self::start_with_workers(settings, 2)
    }

    pub fn start_with_workers(settings: Settings, workers: usize) -> Server {
        Self::start_full(settings, workers, Duration::from_secs(30), None)
    }

    /// A server with the given header timeout and, if given, TLS (handshake timeout = header timeout).
    pub fn start_full(settings: Settings, workers: usize, header: Duration, tls: Option<std::sync::Arc<rustls::ServerConfig>>) -> Server {
        let scheme = if tls.is_some() { "https" } else { "http" };
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(dir.path()).unwrap();
        admin::bootstrap(&db, "admin", PASSWORD).unwrap();
        let admin = admin::issue_token(&db, "admin", "tests").unwrap();
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().worker_threads(workers).build().unwrap();
        let listener = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
        let addr = listener.local_addr().unwrap();
        let state = AppState::new(db, settings);
        rt.spawn(tallyset_server::rollout::clock(state.clone()));
        let app = tallyset_server::router(state, None);
        rt.spawn(async move {
            tallyset_server::serve_with_timeouts(listener, app, tls, header, header).await.unwrap();
        });
        Server { base: format!("{scheme}://{addr}"), admin, dir, _rt: rt }
    }

    pub fn req(&self, method: &str, path: &str, token: Option<&str>, body: Option<Value>) -> Resp {
        self.req_h(method, path, token, body, &[])
    }

    pub fn req_h(&self, method: &str, path: &str, token: Option<&str>, body: Option<Value>, headers: &[(&str, &str)]) -> Resp {
        let url = format!("{}{path}", self.base);
        let mut b = ureq::http::Request::builder().method(method).uri(&url);
        if let Some(t) = token {
            b = b.header("authorization", format!("Bearer {t}"));
        }
        for (k, v) in headers {
            b = b.header(*k, *v);
        }
        let res = match body {
            Some(v) => agent().run(b.header("content-type", "application/json").body(v.to_string()).unwrap()),
            None => agent().run(b.body(()).unwrap()),
        };
        let mut res = res.unwrap();
        let status = res.status().as_u16();
        let headers = res.headers().iter().map(|(k, v)| (k.to_string(), v.to_str().unwrap_or("").to_string())).collect();
        let text = res.body_mut().read_to_string().unwrap_or_default();
        let body = serde_json::from_str(&text).unwrap_or(Value::Null);
        Resp { status, body, text, headers }
    }

    pub fn get(&self, path: &str, token: &str) -> Resp {
        self.req("GET", path, Some(token), None)
    }
    pub fn post(&self, path: &str, token: &str, body: Value) -> Resp {
        self.req("POST", path, Some(token), Some(body))
    }

    /// Project `p`, application `web`, a schema with a secret reference, and a consumer token for `env`.
    pub fn fixture(&self, env: &str) -> String {
        assert_eq!(self.post("/api/v1/projects", &self.admin, json!({"slug": "p"})).status, 201);
        assert_eq!(self.post("/api/v1/projects/p/apps", &self.admin, json!({"slug": "web"})).status, 201);
        let r = self.post("/api/v1/projects/p/apps/web/schemas", &self.admin, json!({"schema": schema(), "message": "initial"}));
        assert_eq!(r.status, 201, "{}", r.text);
        self.consumer_token(env)
    }

    /// An API token for `username`. Users get theirs by signing in; tests take the offline path.
    pub fn token_for(&self, username: &str) -> String {
        let db = Db::open(self.dir.path()).unwrap();
        admin::issue_token(&db, username, "tests").unwrap()
    }

    pub fn consumer_token(&self, env: &str) -> String {
        let r = self.post(&format!("/api/v1/projects/p/apps/web/envs/{env}/tokens"), &self.admin, json!({"name": "fleet"}));
        assert_eq!(r.status, 201, "{}", r.text);
        r.body["token"].as_str().unwrap().to_string()
    }

    pub fn publish(&self, env: &str, doc: Value, expected_seq: Option<i64>) -> Resp {
        let mut body = json!({"content": doc.to_string(), "message": "change"});
        if let Some(h) = expected_seq {
            body["expected_seq"] = json!(h);
        }
        self.post(&format!("/api/v1/projects/p/apps/web/envs/{env}/versions"), &self.admin, body)
    }

    pub fn register(&self, token: &str, instance: &str) {
        let r = self.post("/dist/v1/register", token, json!({"instance_id": instance, "schema_version": 1}));
        assert_eq!(r.status, 200, "{}", r.text);
    }

    pub fn desired(&self, token: &str, instance: &str, have: Option<i64>, wait: u64) -> Resp {
        let have = have.map(|h| format!("&have={h}")).unwrap_or_default();
        self.req("GET", &format!("/dist/v1/desired?instance={instance}{have}&wait={wait}"), Some(token), None)
    }

    pub fn report(&self, token: &str, instance: &str, d: &Value, state: &str) -> Resp {
        self.post(
            "/dist/v1/report",
            token,
            json!({"instance_id": instance, "version_id": d["version_id"], "content_hash": d["content_hash"], "state": state, "reason": "test"}),
        )
    }

    pub fn consumers(&self, env: &str) -> Value {
        let r = self.get(&format!("/api/v1/projects/p/apps/web/envs/{env}/consumers"), &self.admin);
        assert_eq!(r.status, 200, "{}", r.text);
        r.body
    }
}

pub fn schema() -> Value {
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "type": "object",
        "required": ["port"],
        "additionalProperties": false,
        "properties": {
            "port": {"type": "integer", "minimum": 1, "maximum": 65535},
            "mode": {"enum": ["fast", "safe"]},
            "db_password": {"type": "string", "x-tallyset-secret": true}
        }
    })
}
