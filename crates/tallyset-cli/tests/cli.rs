//! The `tallyset` binary end to end: bootstrap, serve, and the operator workflow.

use serde_json::Value;
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_tallyset");
const PASSWORD: &str = "correct horse battery staple";

struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn tallyset(dir: &Path, server: &str, token: &str, args: &[&str]) -> Output {
    Command::new(BIN)
        .args(args)
        .current_dir(dir)
        .env("TALLYSET_SERVER", server)
        .env("TALLYSET_TOKEN", token)
        .env("TALLYSET_PROJECT", "shop")
        .env("TALLYSET_APP", "checkout")
        .env_remove("TALLYSET_ENV")
        .output()
        .unwrap()
}

fn ok(o: &Output) -> String {
    assert!(
        o.status.success(),
        "exit {:?}\nstdout: {}\nstderr: {}",
        o.status.code(),
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).into_owned()
}

/// Bootstrap and serve `dir/data`, logging to `dir/server.log`; the server URL.
fn serve(dir: &Path) -> (Running, String) {
    let data = dir.join("data");
    let boot = Command::new(BIN)
        .args(["admin", "bootstrap", "--data"])
        .arg(&data)
        .env("TALLYSET_PASSWORD", PASSWORD)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    ok(&boot);
    let port = free_port();
    let child = Command::new(BIN)
        .args(["serve", "--listen", &format!("127.0.0.1:{port}"), "--data"])
        .arg(&data)
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(dir.join("server.log")).unwrap())
        .spawn()
        .unwrap();
    let guard = Running(child);
    let started = Instant::now();
    while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(started.elapsed() < Duration::from_secs(20), "server did not start");
        std::thread::sleep(Duration::from_millis(50));
    }
    (guard, format!("http://127.0.0.1:{port}"))
}

#[test]
fn operator_workflow_through_the_binary() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let data = dir.join("data");
    let (guard, server) = serve(dir);

    // Password login yields a token.
    let login = Command::new(BIN).args(["login", "-u", "admin", "--server", &server]).env("TALLYSET_PASSWORD", PASSWORD).output().unwrap();
    let token = ok(&login).trim().to_string();
    assert!(token.starts_with("tsp_"), "{token}");
    let run = |args: &[&str]| tallyset(dir, &server, &token, args);

    ok(&run(&["project", "create", "shop"]));
    ok(&run(&["app", "create", "checkout"]));
    std::fs::write(
        dir.join("schema.yaml"),
        "$schema: https://json-schema.org/draft/2020-12/schema\ntype: object\nrequired: [timeout_ms]\nproperties:\n  timeout_ms: {type: integer, minimum: 1}\n  api_key: {type: string, x-tallyset-secret: true}\n",
    )
    .unwrap();
    ok(&run(&["schema", "push", "schema.yaml", "-m", "first"]));

    std::fs::write(dir.join("bad.toml"), "timeout_ms = 0\napi_key = \"plain-text-key\"\n").unwrap();
    let bad = run(&["config", "validate", "bad.toml"]);
    assert_eq!(bad.status.code(), Some(3));
    let out = String::from_utf8_lossy(&bad.stdout);
    assert!(out.contains("/timeout_ms") && out.contains("/api_key"), "{out}");
    assert!(!out.contains("plain-text-key"), "values are never echoed: {out}");
    assert!(!String::from_utf8_lossy(&bad.stderr).contains("plain-text-key"));

    std::fs::write(dir.join("good.toml"), "timeout_ms = 500\napi_key = \"secret://vault/checkout/api\"\n").unwrap();
    ok(&run(&["config", "validate", "good.toml"]));
    let p = ok(&run(&["config", "publish", "good.toml", "-e", "development", "-m", "initial", "--expect-seq", "0"]));
    assert!(p.contains("#1"), "{p}");
    // Stale expectation: conflict, exit 4.
    let stale = run(&["config", "publish", "good.toml", "-e", "development", "-m", "again", "--expect-seq", "0"]);
    assert_eq!(stale.status.code(), Some(4), "{}", String::from_utf8_lossy(&stale.stderr));

    std::fs::write(dir.join("v2.json"), r#"{"timeout_ms": 900, "api_key": "secret://vault/checkout/api2"}"#).unwrap();
    ok(&run(&["config", "publish", "v2.json", "-e", "development", "-m", "slower"]));
    let diff = ok(&run(&["config", "diff", "-e", "development"]));
    assert!(diff.contains("~ /timeout_ms: 500 → 900"), "{diff}");
    assert!(!diff.contains("api2"), "secret references are masked in diffs: {diff}");

    let rb = ok(&run(&["config", "rollback", "-e", "development", "--to", "1", "-m", "too slow"]));
    assert!(rb.contains("#3"), "{rb}");
    let versions: Value = serde_json::from_str(&ok(&run(&["-o", "json", "config", "versions", "-e", "development"]))).unwrap();
    assert_eq!(versions["versions"][0]["rollback_of_seq"], 1);
    let shown: Value = serde_json::from_str(&ok(&run(&["config", "show", "-e", "development"]))).unwrap();
    assert_eq!(shown["timeout_ms"], 500);

    let ct = ok(&run(&["token", "consumer", "-e", "development", "--name", "fleet"]));
    assert!(ct.trim().starts_with("tsc_"));
    let status = ok(&run(&["status"]));
    assert!(status.contains("development") && status.contains("#3"), "{status}");
    let consumers = ok(&run(&["consumers", "-e", "development"]));
    assert!(consumers.contains("current version: #3"), "{consumers}");
    let audit = ok(&run(&["audit"]));
    assert!(audit.contains("version.rolled_back"), "{audit}");
    let export = ok(&run(&["audit", "--export"]));
    let ids: Vec<i64> = export.lines().map(|l| serde_json::from_str::<Value>(l).unwrap()["id"].as_i64().unwrap()).collect();
    assert!(ids.len() > 5 && ids.windows(2).all(|w| w[0] < w[1]), "oldest first: {ids:?}");
    assert_eq!(ok(&run(&["audit", "--export", "--after", &ids.last().unwrap().to_string()])), "");
    for value in ["plain-text-key", "secret://vault", "timeout_ms"] {
        assert!(!export.contains(value), "the audit export contains {value:?}");
    }
    let prune = ok(&run(&["admin", "prune", "--older-than-days", "90", "--dry-run"]));
    assert!(prune.starts_with("would remove 0 adoption events from before "), "{prune}");
    assert!(ok(&run(&["admin", "prune", "--older-than-days", "90"])).starts_with("removed 0 adoption events"));

    // No access: exit 5.
    assert_eq!(tallyset(dir, &server, "tsp_nope", &["project", "list"]).status.code(), Some(5));
    // Backup while serving.
    ok(&Command::new(BIN).args(["admin", "backup", "--data"]).arg(&data).arg("--to").arg(dir.join("backup.db")).output().unwrap());
    assert!(dir.join("backup.db").metadata().unwrap().len() > 0);

    // The server log holds requests, never credentials or configuration values.
    drop(guard);
    let log = std::fs::read_to_string(dir.join("server.log")).unwrap();
    assert!(log.contains("\"status\":201"), "the log records requests: {log}");
    for needle in [PASSWORD, token.as_str(), ct.trim(), "plain-text-key", "secret://vault", "timeout_ms"] {
        assert!(!log.contains(needle), "the server log contains {needle:?}");
    }
}

#[test]
fn schema_checks_compatibility_and_promotion_through_the_binary() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let (_guard, server) = serve(dir);
    let admin =
        ok(&Command::new(BIN).args(["login", "-u", "admin", "--server", &server]).env("TALLYSET_PASSWORD", PASSWORD).output().unwrap());
    let token = admin.trim().to_string();
    let run = |args: &[&str]| tallyset(dir, &server, &token, args);
    let file = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();

    ok(&run(&["project", "create", "shop"]));
    ok(&run(&["app", "create", "checkout"]));
    file(
        "v1.yaml",
        "type: object\nadditionalProperties: false\nproperties:\n  timeout_ms: {type: integer, maximum: 5000}\n  url: {type: string, x-tallyset-scope: environment}\n",
    );
    ok(&run(&["schema", "push", "v1.yaml", "-m", "first"]));
    file("prod.json", r#"{"timeout_ms": 4000, "url": "https://prod"}"#);
    file("staging.json", r#"{"timeout_ms": 900, "url": "https://staging"}"#);
    ok(&run(&["config", "publish", "prod.json", "-e", "production", "-m", "p"]));
    ok(&run(&["config", "publish", "staging.json", "-e", "staging", "-m", "s"]));

    // A tighter maximum breaks production's current document: `--fail-on breaking` exits 3.
    file(
        "v2.yaml",
        "type: object\nadditionalProperties: false\nproperties:\n  timeout_ms: {type: integer, maximum: 1000}\n  url: {type: string, x-tallyset-scope: environment}\n",
    );
    let check = run(&["schema", "check", "v2.yaml", "--fail-on", "breaking"]);
    assert_eq!(check.status.code(), Some(3));
    let text = String::from_utf8_lossy(&check.stdout);
    assert!(text.contains("verdict: breaking") && text.contains("production #1: INVALID"), "{text}");
    assert!(ok(&run(&["schema", "check", "v2.yaml"])).contains("staging #1: still valid"));

    // A dry run shows the plan and publishes nothing; then promote.
    let plan = ok(&run(&["config", "promote", "-e", "production", "--from", "staging", "--dry-run"]));
    assert!(plan.contains("~ /timeout_ms: 4000 → 900") && plan.contains("kept from production: /url"), "{plan}");
    let stale = run(&["config", "promote", "-e", "production", "--from", "staging", "-m", "ship", "--from-seq", "7"]);
    assert_eq!(stale.status.code(), Some(4), "the source moved on from #7");
    let p = ok(&run(&["config", "promote", "-e", "production", "--from", "staging", "-m", "ship", "--expect-seq", "1", "--from-seq", "1"]));
    assert!(p.contains("#2 from staging #1"), "{p}");
    let shown: Value = serde_json::from_str(&ok(&run(&["config", "show", "-e", "production"]))).unwrap();
    assert_eq!(shown, serde_json::json!({"timeout_ms": 900, "url": "https://prod"}));

    // Diagnostics: healthy server, fleet summary, and the data directory in use by the server.
    let data = dir.join("data");
    let doc = ok(&run(&["doctor", "-p", "shop", "-a", "checkout", "--data", data.to_str().unwrap()]));
    for want in [
        "OK   reachable",
        "OK   token        signed in as admin, administrator",
        "production #2, no consumers",
        "a server is using this directory",
    ] {
        assert!(doc.contains(want), "{want}\n{doc}");
    }
    assert!(!doc.contains(&token) && !doc.contains("https://prod"), "doctor prints no token or value:\n{doc}");
    let bad = tallyset(dir, &server, "tsp_wrong", &["doctor"]);
    assert_eq!(bad.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&bad.stdout).contains("FAIL token"));
    // A second server on the same directory is refused.
    let second = Command::new(BIN).args(["serve", "--listen", "127.0.0.1:0", "--data"]).arg(&data).output().unwrap();
    assert_eq!(second.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&second.stderr).contains("in use"), "{}", String::from_utf8_lossy(&second.stderr));
}

#[test]
fn rollouts_through_the_binary() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let (_guard, server) = serve(dir);
    let admin =
        ok(&Command::new(BIN).args(["login", "-u", "admin", "--server", &server]).env("TALLYSET_PASSWORD", PASSWORD).output().unwrap());
    let token = admin.trim().to_string();
    let run = |args: &[&str]| tallyset(dir, &server, &token, args);
    let file = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();

    ok(&run(&["project", "create", "shop"]));
    ok(&run(&["app", "create", "checkout"]));
    file("schema.yaml", "type: object\nproperties:\n  timeout_ms: {type: integer}\n");
    ok(&run(&["schema", "push", "schema.yaml", "-m", "first"]));
    file("v1.json", r#"{"timeout_ms": 500}"#);
    file("v2.json", r#"{"timeout_ms": 900}"#);
    file("v3.json", r#"{"timeout_ms": 700}"#);
    ok(&run(&["config", "publish", "v1.json", "-e", "development", "-m", "first"]));

    // No instances, no hold: the policy walks both steps by itself.
    let start = ok(&run(&["rollout", "start", "v2.json", "-e", "development", "-m", "slower", "--steps", "50,100", "--hold", "0s"]));
    assert!(start.contains("rollout #1 running: step 1/2 at 50% (#2 from #1)"), "{start}");
    let done = ok(&run(&["rollout", "status", "-e", "development", "--wait"]));
    assert!(done.contains("rollout #1 completed") && done.contains("policy"), "{done}");
    assert!(ok(&run(&["status"])).contains("#2"));

    // A long hold: publishing waits, pause makes `--wait` fail, abort restores the starting content.
    ok(&run(&["rollout", "start", "v3.json", "-e", "development", "-m", "faster", "--hold", "1h", "--select", "region=eu"]));
    let blocked = run(&["config", "publish", "v1.json", "-e", "development", "-m", "meanwhile"]);
    assert_eq!(blocked.status.code(), Some(4), "{}", String::from_utf8_lossy(&blocked.stderr));
    assert!(ok(&run(&["rollout", "pause", "-e", "development", "2"])).contains("rollout #2 paused"));
    let waited = run(&["rollout", "status", "-e", "development", "2", "--wait"]);
    assert_eq!(waited.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&waited.stderr).contains("rollout #2 is paused"));
    ok(&run(&["rollout", "resume", "-e", "development", "2"]));
    let aborted = ok(&run(&["rollout", "abort", "-e", "development", "2"]));
    assert!(aborted.contains("rollout #2 aborted") && aborted.contains("returned to the starting content as #4"), "{aborted}");
    let shown: Value = serde_json::from_str(&ok(&run(&["config", "show", "-e", "development"]))).unwrap();
    assert_eq!(shown["timeout_ms"], 900);
    let list = ok(&run(&["rollout", "list", "-e", "development"]));
    assert!(list.contains("#2 aborted") && list.contains("#1 completed"), "{list}");
    // Acting on an ended rollout conflicts; bad arguments are usage errors.
    assert_eq!(run(&["rollout", "advance", "-e", "development", "2"]).status.code(), Some(4));
    for bad in [["--hold", "5x"], ["--max-failure", "150%"], ["--select", "region"]] {
        let mut args = vec!["rollout", "start", "v3.json", "-e", "development", "-m", "x"];
        args.extend(bad);
        assert_eq!(run(&args).status.code(), Some(2), "{bad:?}");
    }
}

#[test]
fn serve_refuses_plain_http_off_loopback() {
    let tmp = tempfile::tempdir().unwrap();
    let o = Command::new(BIN).args(["serve", "--listen", "0.0.0.0:0", "--data"]).arg(tmp.path()).output().unwrap();
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("refusing to serve plain HTTP"));
}

#[test]
fn usage_errors_exit_2() {
    let o = Command::new(BIN).args(["config", "publish"]).output().unwrap();
    assert_eq!(o.status.code(), Some(2));
    let o = Command::new(BIN).args(["project", "list"]).env_remove("TALLYSET_SERVER").output().unwrap();
    assert_eq!(o.status.code(), Some(2));
}
