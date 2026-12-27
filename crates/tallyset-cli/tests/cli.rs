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

#[test]
fn operator_workflow_through_the_binary() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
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
    let server = format!("http://127.0.0.1:{port}");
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
