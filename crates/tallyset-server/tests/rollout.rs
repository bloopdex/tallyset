//! Progressive delivery (ADR-008) through the HTTP API, with the rollout clock running.

mod common;

use common::Server;
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use tallyset_core::rollout;
use tallyset_server::Settings;

fn server() -> Server {
    Server::start_with(Settings { rollout_tick: Duration::from_millis(50), ..Settings::default() })
}

fn path(env: &str) -> String {
    format!("/api/v1/projects/p/apps/web/envs/{env}/rollouts")
}

fn start(s: &Server, env: &str, doc: Value, policy: Value) -> Value {
    let mut body = json!({"content": doc.to_string(), "message": "roll out"});
    body.as_object_mut().unwrap().extend(policy.as_object().unwrap().clone());
    let r = s.post(&path(env), &s.admin, body);
    assert_eq!(r.status, 201, "{}", r.text);
    r.body
}

fn status(s: &Server, env: &str, id: i64) -> Value {
    let r = s.get(&format!("{}/{id}", path(env)), &s.admin);
    assert_eq!(r.status, 200, "{}", r.text);
    r.body
}

fn act(s: &Server, env: &str, id: i64, action: &str, token: &str) -> common::Resp {
    s.post(&format!("{}/{id}/{action}", path(env)), token, json!({}))
}

fn eventually(what: &str, mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !f() {
        assert!(Instant::now() < end, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// The environment's published version.
fn head_seq(s: &Server, env: &str) -> i64 {
    let app = s.get("/api/v1/projects/p/apps/web", &s.admin).body;
    let e = app["environments"].as_array().unwrap().iter().find(|e| e["environment"] == env).unwrap().clone();
    e["head"]["seq"].as_i64().unwrap()
}

/// What the server tells this instance to run.
fn told(s: &Server, tok: &str, instance: &str) -> Value {
    let r = s.desired(tok, instance, None, 0);
    assert_eq!(r.status, 200, "{}", r.text);
    r.body
}

#[test]
fn a_rollout_reaches_a_deterministic_share_then_everyone() {
    let s = server();
    let tok = s.fixture("staging");
    assert_eq!(s.publish("staging", json!({"port": 1, "mode": "safe"}), None).status, 201);
    let ids: Vec<String> = (0..40).map(|i| format!("i-{i}")).collect();
    for id in &ids {
        s.register(&tok, id);
    }
    let r = start(&s, "staging", json!({"port": 2, "mode": "safe"}), json!({"steps": [25, 100], "hold_seconds": 0, "min_confirmed": 2}));
    let (id, v) = (r["id"].as_i64().unwrap(), r["version"]["id"].as_i64().unwrap());
    assert_eq!(r["state"], "running");
    assert_eq!(r["percent"], 25);
    assert_eq!(r["version"]["seq"], 2);
    assert_eq!(r["baseline"]["seq"], 1);

    // Exactly the instances the bucket function selects get the new version; the head is unchanged.
    let chosen: Vec<&String> = ids.iter().filter(|i| rollout::selected(id, i, 25, true)).collect();
    assert!(!chosen.is_empty() && chosen.len() < ids.len());
    for i in &ids {
        let d = told(&s, &tok, i);
        assert_eq!(d["version_id"] == v, chosen.contains(&i), "{i}");
    }
    assert_eq!(head_seq(&s, "staging"), 1);

    // Two confirmations make the first step healthy; it advances to 100 and completes.
    for i in chosen.iter().take(2) {
        let d = told(&s, &tok, i);
        for state in ["delivered", "applied", "confirmed"] {
            assert_eq!(s.report(&tok, i, &d, state).status, 200);
        }
    }
    eventually("completed", || status(&s, "staging", id)["state"] == "completed");
    for i in &ids {
        assert_eq!(told(&s, &tok, i)["version_id"], v);
    }
    let st = status(&s, "staging", id);
    let actions: Vec<&str> = st["events"].as_array().unwrap().iter().map(|e| e["action"].as_str().unwrap()).collect();
    assert_eq!(actions, ["created", "started", "advanced", "completed"]);
    assert_eq!(st["events"][2]["actor"], Value::Null, "the policy advanced it, not a person");
    assert_eq!(head_seq(&s, "staging"), 2);
}

#[test]
fn failures_roll_back_and_everyone_returns_to_the_baseline_content() {
    let s = server();
    let tok = s.fixture("staging");
    let base = s.publish("staging", json!({"port": 1, "mode": "safe"}), None);
    let base_hash = base.body["content_hash"].clone();
    let ids: Vec<String> = (0..10).map(|i| format!("i-{i}")).collect();
    for id in &ids {
        s.register(&tok, id);
    }
    let r = start(
        &s,
        "staging",
        json!({"port": 2, "mode": "safe"}),
        json!({"steps": [50, 100], "hold_seconds": 3600, "max_failure_ratio": 0.1}),
    );
    let id = r["id"].as_i64().unwrap();
    let canary = ids.iter().find(|i| rollout::selected(id, i, 50, true)).unwrap();
    let d = told(&s, &tok, canary);
    assert_eq!(d["seq"], 2);
    s.report(&tok, canary, &d, "delivered");
    s.report(&tok, canary, &d, "rejected");

    eventually("rolled back", || status(&s, "staging", id)["state"] == "rolled_back");
    let st = status(&s, "staging", id);
    assert_eq!(st["restored_seq"], 3, "the baseline's content, as a new version");
    let last = st["events"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(last["action"], "rolled_back");
    assert_eq!(last["detail"]["by"], "policy");
    assert_eq!(last["detail"]["health"]["failed"], 1);
    for i in &ids {
        let d = told(&s, &tok, i);
        assert_eq!((d["seq"].as_i64(), &d["content_hash"]), (Some(3), &base_hash), "{i}");
    }
    let audit = s.get("/api/v1/projects/p/audit", &s.admin).text;
    assert!(audit.contains("rollout.rolled_back") && audit.contains("tallyset:rollout"), "{audit}");
    // Publishing works again.
    assert_eq!(s.publish("staging", json!({"port": 4, "mode": "safe"}), Some(3)).status, 201);
}

#[test]
fn pause_resume_advance_abort_and_nothing_else_publishes_meanwhile() {
    let s = server();
    let tok = s.fixture("staging");
    assert_eq!(s.publish("staging", json!({"port": 1, "mode": "safe"}), None).status, 201);
    s.register(&tok, "a");
    let r = start(&s, "staging", json!({"port": 2, "mode": "safe"}), json!({"steps": [10, 60, 100], "hold_seconds": 3600}));
    let id = r["id"].as_i64().unwrap();

    let blocked = s.publish("staging", json!({"port": 3, "mode": "safe"}), None);
    assert_eq!(blocked.status, 409, "{}", blocked.text);
    assert_eq!(blocked.body["error"]["code"], "rollout_active");
    let rb = s.post("/api/v1/projects/p/apps/web/envs/staging/rollback", &s.admin, json!({"to_seq": 1, "message": "x"}));
    assert_eq!(rb.body["error"]["code"], "rollout_active");
    let second = s.post(&path("staging"), &s.admin, json!({"content": "{\"port\": 5, \"mode\": \"safe\"}", "message": "x"}));
    assert_eq!(second.body["error"]["code"], "rollout_active");

    assert_eq!(act(&s, "staging", id, "pause", &s.admin).body["state"], "paused");
    assert_eq!(act(&s, "staging", id, "pause", &s.admin).body["error"]["code"], "wrong_state");
    assert_eq!(act(&s, "staging", id, "resume", &s.admin).body["state"], "running");
    let adv = act(&s, "staging", id, "advance", &s.admin);
    assert_eq!((adv.body["state"].as_str(), adv.body["percent"].as_i64()), (Some("running"), Some(60)), "{}", adv.text);
    assert_eq!(act(&s, "staging", id, "explode", &s.admin).status, 404);

    let ab = act(&s, "staging", id, "abort", &s.admin);
    assert_eq!(ab.body["state"], "aborted", "{}", ab.text);
    assert_eq!(ab.body["restored_seq"], 3);
    assert_eq!(told(&s, &tok, "a")["seq"], 3);
    assert_eq!(act(&s, "staging", id, "resume", &s.admin).body["error"]["code"], "wrong_state");
    assert_eq!(s.publish("staging", json!({"port": 3, "mode": "safe"}), Some(3)).status, 201);
    let all = s.get(&path("staging"), &s.admin);
    assert_eq!(all.body["rollouts"][0]["state"], "aborted");
}

#[test]
fn protected_environments_need_someone_else_to_approve() {
    let s = server();
    let tok = s.fixture("production");
    assert_eq!(s.publish("production", json!({"port": 1, "mode": "safe"}), None).status, 201);
    s.register(&tok, "a");
    for (user, role) in [("ana", "approver"), ("mia", "maintainer")] {
        assert_eq!(s.post("/api/v1/users", &s.admin, json!({"username": user, "password": common::PASSWORD})).status, 201);
        assert_eq!(s.req("PUT", &format!("/api/v1/projects/p/members/{user}"), Some(&s.admin), Some(json!({"role": role}))).status, 204);
    }
    let (ana, mia) = (s.token_for("ana"), s.token_for("mia"));

    let r = start(&s, "production", json!({"port": 2, "mode": "safe"}), json!({"steps": [100], "hold_seconds": 3600}));
    let id = r["id"].as_i64().unwrap();
    assert_eq!(r["state"], "pending_approval");
    assert_eq!(told(&s, &tok, "a")["seq"], 1, "nobody is told before approval");

    let own = act(&s, "production", id, "approve", &s.admin);
    assert_eq!(own.status, 403, "not by its creator, administrator or not: {}", own.text);
    assert_eq!(act(&s, "production", id, "approve", &mia).status, 403, "maintainers cannot approve");
    let ok = act(&s, "production", id, "approve", &ana);
    assert_eq!(ok.body["state"], "running", "{}", ok.text);
    assert_eq!(ok.body["approved_by"], "user:ana");
    assert_eq!(told(&s, &tok, "a")["seq"], 2);

    // Stopping is cheap; going forward again needs an approver.
    assert_eq!(act(&s, "production", id, "pause", &mia).body["state"], "paused");
    assert_eq!(act(&s, "production", id, "resume", &mia).status, 403);
    assert_eq!(act(&s, "production", id, "abort", &mia).body["state"], "aborted");
}

#[test]
fn scheduled_rollouts_wait_and_selectors_choose_who_takes_part() {
    let s = server();
    let tok = s.fixture("staging");
    assert_eq!(s.publish("staging", json!({"port": 1, "mode": "safe"}), None).status, 201);
    for (id, region) in [("eu-1", "eu"), ("eu-2", "eu"), ("us-1", "us")] {
        let r = s.post("/dist/v1/register", &tok, json!({"instance_id": id, "schema_version": 1, "labels": {"region": region}}));
        assert_eq!(r.status, 200);
    }
    let at = jiff::Timestamp::now() + jiff::SignedDuration::from_millis(1500);
    let r = start(
        &s,
        "staging",
        json!({"port": 2, "mode": "safe"}),
        json!({"steps": [100], "hold_seconds": 3600, "selector": {"region": "eu"}, "start_at": at.to_string()}),
    );
    let id = r["id"].as_i64().unwrap();
    assert_eq!(r["state"], "scheduled");
    assert_eq!(told(&s, &tok, "eu-1")["seq"], 1);
    eventually("started", || status(&s, "staging", id)["state"] == "running");
    assert_eq!(told(&s, &tok, "eu-1")["seq"], 2);
    assert_eq!(told(&s, &tok, "eu-2")["seq"], 2);
    assert_eq!(told(&s, &tok, "us-1")["seq"], 1, "outside the selector: the baseline until the rollout completes");
    let st = status(&s, "staging", id);
    assert_eq!((st["health"]["eligible"].as_i64(), st["health"]["targeted"].as_i64()), (Some(2), Some(2)));
}

#[test]
fn rollouts_are_validated_like_publishing() {
    let s = server();
    s.fixture("staging");
    let none = s.post(&path("staging"), &s.admin, json!({"content": "{\"port\": 2, \"mode\": \"safe\"}", "message": "x"}));
    assert_eq!(none.body["error"]["code"], "no_baseline", "{}", none.text);
    assert_eq!(s.publish("staging", json!({"port": 1, "mode": "safe"}), None).status, 201);
    let bad_steps =
        s.post(&path("staging"), &s.admin, json!({"content": "{\"port\": 2, \"mode\": \"safe\"}", "message": "x", "steps": [50, 20]}));
    assert_eq!(bad_steps.status, 422, "{}", bad_steps.text);
    let invalid = s.post(&path("staging"), &s.admin, json!({"content": "{\"port\": \"x\", \"mode\": \"safe\"}", "message": "x"}));
    assert_eq!(invalid.status, 422);
    let same = s.post(&path("staging"), &s.admin, json!({"content": "{\"port\": 1, \"mode\": \"safe\"}", "message": "x"}));
    assert_eq!(same.body["error"]["code"], "unchanged");
    let cas =
        s.post(&path("staging"), &s.admin, json!({"content": "{\"port\": 2, \"mode\": \"safe\"}", "message": "x", "expected_seq": 0}));
    assert_eq!(cas.body["error"]["code"], "head_moved");
}

#[test]
fn an_instance_that_goes_silent_after_taking_the_version_counts_as_failed() {
    let s = Server::start_with(Settings {
        rollout_tick: Duration::from_millis(50),
        stale_after: Duration::from_secs(1),
        ..Settings::default()
    });
    let tok = s.fixture("staging");
    assert_eq!(s.publish("staging", json!({"port": 1, "mode": "safe"}), None).status, 201);
    s.register(&tok, "a");
    let r = start(&s, "staging", json!({"port": 2, "mode": "safe"}), json!({"steps": [100], "hold_seconds": 0}));
    let id = r["id"].as_i64().unwrap();
    // Told the new version, acknowledged it, then nothing more: it crashed applying it.
    let d = told(&s, &tok, "a");
    assert_eq!(s.report(&tok, "a", &d, "delivered").status, 200);
    eventually("rolled back", || status(&s, "staging", id)["state"] == "rolled_back");
    // An ended rollout shows the health it ended with, not today's fleet.
    let h = status(&s, "staging", id)["health"].clone();
    assert_eq!((h["targeted"].as_i64(), h["failed"].as_i64(), h["active"].as_i64()), (Some(1), Some(1), Some(0)), "{h}");
    assert_eq!(head_seq(&s, "staging"), 3);
    let metrics = s.get("/metrics", &s.admin).text;
    assert!(metrics.contains("tallyset_rollouts{state=\"rolled_back\"} 1"), "{metrics}");
}
