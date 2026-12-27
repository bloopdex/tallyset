//! Tallyset Rust SDK.
//!
//! A [`Watcher`] runs one background thread that keeps the application on the version the
//! server wants it on, and tells the server, per version, how far it got:
//!
//! 1. long-poll `/dist/v1/desired` with the version it holds;
//! 2. on a new version, report `delivered`, resolve `secret://` references locally (the server
//!    never sees secret values), and call your [`Handler::apply`];
//! 3. `apply` failing reports `rejected` (the previous configuration stays); succeeding reports
//!    `applied`, then [`Handler::confirm`] decides `confirmed` or `failed` — on `failed` the
//!    previous configuration is applied again;
//! 4. confirmed versions are written to a last-known-good cache (with references, never with
//!    resolved secrets), so the next start works even when the server does not.
//!
//! Delivery is at-least-once and level-triggered: after an outage the application jumps straight
//! to the newest version, and `apply` must be idempotent.

use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tallyset_core::adoption::AdoptionState;
use tallyset_core::protocol::{Desired, RegisterRequest};

pub use tallyset_core::adoption::AdoptionState as State;

/// What the application does with a configuration document.
pub trait Handler: Send + 'static {
    /// Make `doc` (secrets resolved) the running configuration. `Err` rejects the version; the
    /// reason is sent to the server, so it must not contain secret values.
    fn apply(&mut self, doc: &Value) -> Result<(), String>;
    /// After `apply`: is the application healthy on it? `Err` marks the version failed and the
    /// previous configuration is applied again.
    fn confirm(&mut self, _doc: &Value) -> Result<(), String> {
        Ok(())
    }
}

impl<F: FnMut(&Value) -> Result<(), String> + Send + 'static> Handler for F {
    fn apply(&mut self, doc: &Value) -> Result<(), String> {
        self(doc)
    }
}

/// Resolves `secret://<provider>/<path>` references for one provider.
pub trait SecretResolver: Send + Sync {
    /// The `<provider>` this resolver serves.
    fn provider(&self) -> &str;
    /// The secret for `path`. Errors must not contain the secret.
    fn resolve(&self, path: &str) -> Result<String, String>;
}

/// `secret://env/NAME` → the environment variable `NAME`.
pub struct EnvSecrets;

impl SecretResolver for EnvSecrets {
    fn provider(&self) -> &str {
        "env"
    }
    fn resolve(&self, path: &str) -> Result<String, String> {
        std::env::var(path).map_err(|_| format!("environment variable `{path}` is not set"))
    }
}

/// `secret://file/NAME` → the trimmed contents of `<dir>/NAME` (e.g. a mounted secrets volume).
pub struct FileSecrets(pub PathBuf);

impl SecretResolver for FileSecrets {
    fn provider(&self) -> &str {
        "file"
    }
    fn resolve(&self, path: &str) -> Result<String, String> {
        let rel = Path::new(path);
        if rel.is_absolute() || rel.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
            return Err(format!("`{path}` must be a plain relative path"));
        }
        std::fs::read_to_string(self.0.join(rel))
            .map(|s| s.trim_end().to_string())
            .map_err(|e| format!("cannot read secret file `{path}`: {}", e.kind()))
    }
}

/// Replace every `secret://provider/path` string in `doc` using `resolvers`.
pub fn resolve_secrets(doc: &Value, resolvers: &[Box<dyn SecretResolver>]) -> Result<Value, String> {
    match doc {
        Value::String(s) if s.starts_with("secret://") => {
            let rest = &s["secret://".len()..];
            let (provider, path) = rest.split_once('/').ok_or_else(|| format!("malformed secret reference `{s}`"))?;
            let r = resolvers
                .iter()
                .find(|r| r.provider() == provider)
                .ok_or_else(|| format!("no resolver for secret provider `{provider}`"))?;
            r.resolve(path).map(Value::String)
        }
        Value::Array(items) => items.iter().map(|v| resolve_secrets(v, resolvers)).collect::<Result<_, _>>().map(Value::Array),
        Value::Object(map) => {
            map.iter().map(|(k, v)| Ok((k.clone(), resolve_secrets(v, resolvers)?))).collect::<Result<_, String>>().map(Value::Object)
        }
        other => Ok(other.clone()),
    }
}

/// Watcher settings.
pub struct Options {
    /// Server base URL, e.g. `https://tallyset.internal:8470`.
    pub server: String,
    /// Consumer token (`tsc_…`) for one application in one environment.
    pub token: String,
    /// Stable identity of this instance (host name, pod name…).
    pub instance_id: String,
    pub app_version: Option<String>,
    /// The schema version this build was written against.
    pub schema_version: Option<i64>,
    pub labels: BTreeMap<String, String>,
    /// Directory for the last-known-good cache; `None` disables it.
    pub cache_dir: Option<PathBuf>,
    pub secrets: Vec<Box<dyn SecretResolver>>,
    /// Long-poll duration (server caps it at 60 s).
    pub wait: Duration,
    /// Longest pause between retries after errors.
    pub max_backoff: Duration,
}

impl Options {
    pub fn new(server: impl Into<String>, token: impl Into<String>, instance_id: impl Into<String>) -> Options {
        Options {
            server: server.into().trim_end_matches('/').to_string(),
            token: token.into(),
            instance_id: instance_id.into(),
            app_version: None,
            schema_version: None,
            labels: BTreeMap::new(),
            cache_dir: None,
            secrets: vec![Box::new(EnvSecrets)],
            wait: Duration::from_secs(25),
            max_backoff: Duration::from_secs(30),
        }
    }
}

/// Where the running configuration came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Server,
    Cache,
}

/// What the watcher knows right now.
#[derive(Debug, Clone, Default)]
pub struct Status {
    /// The running version, if any: (version id, seq, content hash, source).
    pub running: Option<(i64, i64, String, Source)>,
    /// The last version seen from the server and what became of it here.
    pub last: Option<(i64, AdoptionState)>,
    /// The most recent connection or protocol error, cleared on success.
    pub last_error: Option<String>,
    pub connected: bool,
}

pub struct Watcher {
    stop: Arc<AtomicBool>,
    status: Arc<Mutex<Status>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Watcher {
    /// Start watching. If the cache holds a last-known-good version, it is applied before this
    /// returns, so the application can start without the server.
    pub fn start(opts: Options, mut handler: impl Handler) -> Watcher {
        let stop = Arc::new(AtomicBool::new(false));
        let status = Arc::new(Mutex::new(Status::default()));
        let mut running: Option<Desired> = None;
        if let Some(cached) = opts.cache_dir.as_deref().and_then(|d| read_cache(d, &opts.instance_id))
            && let Ok(doc) = resolve_secrets(&cached.document, &opts.secrets)
            && handler.apply(&doc).is_ok()
        {
            status.lock().expect("status").running = Some((cached.version_id, cached.seq, cached.content_hash.clone(), Source::Cache));
            running = Some(cached);
        }
        let (s, st) = (stop.clone(), status.clone());
        let thread = std::thread::Builder::new()
            .name("tallyset-watcher".into())
            .spawn(move || {
                Loop {
                    have: running.as_ref().map(|d| d.version_id),
                    from_cache: running.is_some(),
                    opts,
                    handler,
                    running,
                    stop: s,
                    status: st,
                    agent: agent(),
                }
                .run()
            })
            .expect("spawn watcher thread");
        Watcher { stop, status, thread: Some(thread) }
    }

    pub fn status(&self) -> Status {
        self.status.lock().expect("status").clone()
    }

    /// Stop after the current request (at most one long-poll period).
    pub fn stop(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(90)))
        .user_agent(concat!("tallyset-sdk-rust/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

struct Loop<H> {
    opts: Options,
    handler: H,
    /// The configuration running now.
    running: Option<Desired>,
    /// The newest version id seen (adopted or not), sent as `have` so it is not re-sent.
    have: Option<i64>,
    /// `running` came from the cache and the server has not been told yet.
    from_cache: bool,
    stop: Arc<AtomicBool>,
    status: Arc<Mutex<Status>>,
    agent: ureq::Agent,
}

enum Poll {
    New(Desired),
    Same,
    NotRegistered,
}

impl<H: Handler> Loop<H> {
    fn run(mut self) {
        let mut registered = false;
        let mut backoff = Duration::from_millis(500);
        while !self.stop.load(Ordering::SeqCst) {
            let step = if registered { self.poll() } else { self.register().map(|_| Poll::Same) };
            match step {
                Ok(p) => {
                    registered = !matches!(p, Poll::NotRegistered);
                    backoff = Duration::from_millis(500);
                    self.set(|s| {
                        s.connected = true;
                        s.last_error = None;
                    });
                    if registered && self.from_cache {
                        self.from_cache = false;
                        if let Some(d) = self.running.clone() {
                            self.report(&d, AdoptionState::Confirmed, Some("running from the local last-known-good cache".into()));
                        }
                    }
                    if let Poll::New(d) = p {
                        self.adopt(d);
                    }
                }
                Err(e) => {
                    self.set(|s| {
                        s.connected = false;
                        s.last_error = Some(e);
                    });
                    self.sleep(jitter(backoff));
                    backoff = (backoff * 2).min(self.opts.max_backoff);
                }
            }
        }
    }

    fn set(&self, f: impl FnOnce(&mut Status)) {
        f(&mut self.status.lock().expect("status"));
    }

    fn sleep(&self, d: Duration) {
        let end = std::time::Instant::now() + d;
        while !self.stop.load(Ordering::SeqCst) && std::time::Instant::now() < end {
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn request(&self, method: &str, path: &str, body: Option<Value>) -> Result<(u16, Value), String> {
        let b = ureq::http::Request::builder()
            .method(method)
            .uri(format!("{}{path}", self.opts.server))
            .header("authorization", format!("Bearer {}", self.opts.token));
        let res = match body {
            Some(v) => self.agent.run(b.header("content-type", "application/json").body(v.to_string()).map_err(|e| e.to_string())?),
            None => self.agent.run(b.body(()).map_err(|e| e.to_string())?),
        };
        let mut res = res.map_err(|e| format!("cannot reach the server: {e}"))?;
        let status = res.status().as_u16();
        let text = res.body_mut().read_to_string().unwrap_or_default();
        Ok((status, serde_json::from_str(&text).unwrap_or(Value::Null)))
    }

    fn register(&self) -> Result<(), String> {
        let req = RegisterRequest {
            instance_id: self.opts.instance_id.clone(),
            app_version: self.opts.app_version.clone(),
            schema_version: self.opts.schema_version,
            labels: self.opts.labels.clone(),
        };
        match self.request("POST", "/dist/v1/register", Some(serde_json::to_value(req).expect("serializes")))? {
            (200, _) => Ok(()),
            (status, v) => Err(format!("register: HTTP {status} {}", v["error"]["message"])),
        }
    }

    fn poll(&self) -> Result<Poll, String> {
        let have = self.have.map(|h| format!("&have={h}")).unwrap_or_default();
        let path = format!("/dist/v1/desired?instance={}{have}&wait={}", encode(&self.opts.instance_id), self.opts.wait.as_secs());
        match self.request("GET", &path, None)? {
            (200, v) => serde_json::from_value(v).map(Poll::New).map_err(|e| format!("desired: unexpected body: {e}")),
            (204, _) => Ok(Poll::Same),
            (409, v) if v["error"]["code"] == "not_registered" => Ok(Poll::NotRegistered),
            (status, v) => Err(format!("desired: HTTP {status} {}", v["error"]["message"])),
        }
    }

    fn report(&self, d: &Desired, state: AdoptionState, reason: Option<String>) {
        let body = json!({"instance_id": self.opts.instance_id, "version_id": d.version_id, "content_hash": d.content_hash, "state": state, "reason": reason});
        // Reports are idempotent on the server: retrying a lost one is safe.
        for attempt in 0..3 {
            match self.request("POST", "/dist/v1/report", Some(body.clone())) {
                Ok((200, _)) => break,
                Ok((409, _)) | Ok((404, _)) => break, // the server will not accept it; retrying will not change that
                _ if attempt < 2 => self.sleep(Duration::from_millis(300 * (attempt + 1))),
                _ => {}
            }
        }
        self.set(|s| s.last = Some((d.version_id, state)));
    }

    fn adopt(&mut self, d: Desired) {
        self.report(&d, AdoptionState::Delivered, None);
        // Same bytes as what runs (e.g. a rollback to them): nothing to apply.
        if self.running.as_ref().is_some_and(|r| r.content_hash == d.content_hash) {
            self.report(&d, AdoptionState::Applied, None);
            self.report(&d, AdoptionState::Confirmed, Some("content unchanged".into()));
            self.became_running(d);
            return;
        }
        let doc = match resolve_secrets(&d.document, &self.opts.secrets) {
            Ok(doc) => doc,
            Err(e) => {
                self.report(&d, AdoptionState::Rejected, Some(e));
                self.keep_running_marker(d);
                return;
            }
        };
        if let Err(e) = self.handler.apply(&doc) {
            self.report(&d, AdoptionState::Rejected, Some(e));
            self.keep_running_marker(d);
            return;
        }
        self.report(&d, AdoptionState::Applied, None);
        match self.handler.confirm(&doc) {
            Ok(()) => {
                self.report(&d, AdoptionState::Confirmed, None);
                self.became_running(d);
            }
            Err(e) => {
                self.report(&d, AdoptionState::Failed, Some(e));
                // Back to what ran before, if anything did.
                if let Some(prev) = &self.running
                    && let Ok(doc) = resolve_secrets(&prev.document, &self.opts.secrets)
                {
                    let _ = self.handler.apply(&doc);
                }
                self.keep_running_marker(d);
            }
        }
    }

    /// A version that was not adopted is still "seen": poll with its id so the server does not
    /// send it again, while the running configuration stays as it is.
    fn keep_running_marker(&mut self, d: Desired) {
        self.have = Some(d.version_id);
    }

    fn became_running(&mut self, d: Desired) {
        if let Some(dir) = &self.opts.cache_dir
            && let Err(e) = write_cache(dir, &self.opts.instance_id, &d)
        {
            self.set(|s| s.last_error = Some(format!("cache: {e}")));
        }
        self.set(|s| s.running = Some((d.version_id, d.seq, d.content_hash.clone(), Source::Server)));
        self.have = Some(d.version_id);
        self.running = Some(d);
    }
}

fn jitter(d: Duration) -> Duration {
    // Spread reconnects of a fleet without a random-number dependency.
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|t| t.subsec_nanos()).unwrap_or(0);
    d + d.mul_f64(f64::from(nanos % 1000) / 2000.0)
}

fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

fn cache_path(dir: &Path, instance: &str) -> PathBuf {
    dir.join(format!("tallyset-lkg-{}.json", encode(instance)))
}

fn read_cache(dir: &Path, instance: &str) -> Option<Desired> {
    let text = std::fs::read_to_string(cache_path(dir, instance)).ok()?;
    let d: Desired = serde_json::from_str(&text).ok()?;
    // A cache that does not match its own hash is ignored, not trusted.
    let doc = tallyset_core::document::Document::from_value(d.document.clone()).ok()?;
    (doc.hash == d.content_hash).then_some(d)
}

/// Write-then-rename, so a crash never leaves a half-written cache.
fn write_cache(dir: &Path, instance: &str, d: &Desired) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let path = cache_path(dir, instance);
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec(d).expect("serializes"))?;
    std::fs::rename(tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixed;
    impl SecretResolver for Fixed {
        fn provider(&self) -> &str {
            "vault"
        }
        fn resolve(&self, path: &str) -> Result<String, String> {
            Ok(format!("value-of-{path}"))
        }
    }

    #[test]
    fn resolves_nested_references_and_reports_unknown_providers() {
        let doc = json!({"a": "secret://vault/db/pw", "b": ["x", {"c": "secret://vault/k"}], "n": 1});
        let r: Vec<Box<dyn SecretResolver>> = vec![Box::new(Fixed)];
        let out = resolve_secrets(&doc, &r).unwrap();
        assert_eq!(out, json!({"a": "value-of-db/pw", "b": ["x", {"c": "value-of-k"}], "n": 1}));
        assert!(resolve_secrets(&json!({"a": "secret://aws/x"}), &r).unwrap_err().contains("aws"));
        assert!(resolve_secrets(&json!("secret://novault"), &r).is_err());
    }

    #[test]
    fn file_secrets_refuse_escapes() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("pw"), "hunter2\n").unwrap();
        let f = FileSecrets(dir.path().to_path_buf());
        assert_eq!(f.resolve("pw").unwrap(), "hunter2");
        assert!(f.resolve("../pw").is_err());
        assert!(f.resolve("/etc/passwd").is_err());
    }

    #[test]
    fn cache_round_trips_and_rejects_tampering() {
        let dir = tempfile::tempdir().unwrap();
        let doc = json!({"port": 1});
        let hash = tallyset_core::document::Document::from_value(doc.clone()).unwrap().hash;
        let d = Desired { version_id: 7, seq: 2, content_hash: hash, schema_version: 1, document: doc };
        write_cache(dir.path(), "i/1", &d).unwrap();
        assert_eq!(read_cache(dir.path(), "i/1").unwrap(), d);
        let path = cache_path(dir.path(), "i/1");
        std::fs::write(&path, std::fs::read_to_string(&path).unwrap().replace("\"port\":1", "\"port\":2")).unwrap();
        assert!(read_cache(dir.path(), "i/1").is_none());
    }
}
