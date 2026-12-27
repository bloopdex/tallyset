mod common;

use common::{PASSWORD, Server};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

#[test]
fn publish_deliver_and_track_adoption_end_to_end() {
    let s = Server::start();
    let tok = s.fixture("development");
    let v1 = s.publish("development", json!({"port": 8080, "db_password": "secret://vault/web/db"}), Some(0));
    assert_eq!(v1.status, 201, "{}", v1.text);
    assert_eq!(v1.body["seq"], 1);

    s.register(&tok, "web-1");
    let d = s.desired(&tok, "web-1", None, 0);
    assert_eq!(d.status, 200, "{}", d.text);
    assert_eq!(d.body["document"]["port"], 8080);
    assert_eq!(d.body["seq"], 1);
    // Holding the desired version: nothing to deliver.
    assert_eq!(s.desired(&tok, "web-1", d.body["version_id"].as_i64(), 0).status, 204);

    let c = s.consumers("development");
    assert_eq!(c["consumers"][0]["head_state"], "pending");

    for state in ["delivered", "applied", "confirmed"] {
        let r = s.report(&tok, "web-1", &d.body, state);
        assert_eq!(r.status, 200, "{}", r.text);
        assert_eq!(r.body["outcome"], "recorded");
        assert_eq!(r.body["state"], state);
    }
    let c = s.consumers("development");
    assert_eq!(c["consumers"][0]["head_state"], "confirmed");
    assert_eq!(c["consumers"][0]["running_seq"], 1);
    assert_eq!(c["summary"]["states"]["confirmed"], 1);

    // The application view shows the same, per environment.
    let app = s.get("/api/v1/projects/p/apps/web", &s.admin);
    let dev = &app.body["environments"][0];
    assert_eq!(dev["environment"], "development");
    assert_eq!(dev["adoption"]["states"]["confirmed"], 1);
}

#[test]
fn publish_is_compare_and_swap_and_refuses_no_ops() {
    let s = Server::start();
    s.fixture("development");
    let v1 = s.publish("development", json!({"port": 1}), Some(0));
    assert_eq!(v1.status, 201);
    // Someone else's view of "no head" is stale now.
    let stale = s.publish("development", json!({"port": 2}), Some(0));
    assert_eq!(stale.status, 409);
    assert_eq!(stale.body["error"]["code"], "head_moved");
    assert_eq!(stale.body["error"]["details"]["actual_seq"], 1);
    let same = s.publish("development", json!({"port": 1}), v1.body["seq"].as_i64());
    assert_eq!(same.status, 409);
    assert_eq!(same.body["error"]["code"], "unchanged");
    let v2 = s.publish("development", json!({"port": 2}), v1.body["seq"].as_i64());
    assert_eq!(v2.status, 201);
    assert_eq!(v2.body["parent_seq"], 1);
}

#[test]
fn two_operators_racing_one_wins_one_gets_a_conflict() {
    let s = Server::start();
    s.fixture("development");
    let base = s.publish("development", json!({"port": 1}), Some(0)).body["seq"].as_i64();
    let s = std::sync::Arc::new(s);
    let handles: Vec<_> = (0..8)
        .map(|i| {
            let s = s.clone();
            std::thread::spawn(move || s.publish("development", json!({"port": 100 + i}), base).status)
        })
        .collect();
    let statuses: Vec<u16> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(statuses.iter().filter(|&&x| x == 201).count(), 1, "{statuses:?}");
    assert_eq!(statuses.iter().filter(|&&x| x == 409).count(), 7, "{statuses:?}");
}

#[test]
fn invalid_documents_are_refused_without_echoing_values() {
    let s = Server::start();
    s.fixture("development");
    let canary = "CANARY-plaintext-Zq81-do-not-echo";
    let r = s.publish("development", json!({"port": 99999, "db_password": canary, "mode": canary}), Some(0));
    assert_eq!(r.status, 422);
    assert!(!r.text.contains(canary), "the response echoes a value: {}", r.text);
    let pointers: Vec<&str> =
        r.body["error"]["details"]["report"]["violations"].as_array().unwrap().iter().map(|v| v["pointer"].as_str().unwrap()).collect();
    assert!(pointers.contains(&"/port") && pointers.contains(&"/db_password") && pointers.contains(&"/mode"), "{pointers:?}");
    // Validation-only endpoint: same rules.
    let v =
        s.post("/api/v1/projects/p/apps/web/validate", &s.admin, json!({"content": json!({"port": 1, "db_password": canary}).to_string()}));
    assert_eq!(v.status, 200);
    assert_eq!(v.body["valid"], false);
    assert!(!v.text.contains(canary));
    // Nothing reached the audit log either.
    let a = s.get("/api/v1/audit", &s.admin);
    assert!(!a.text.contains(canary));
}

#[test]
fn yaml_and_toml_publish_the_same_canonical_content() {
    let s = Server::start();
    s.fixture("development");
    let r = s.post(
        "/api/v1/projects/p/apps/web/envs/development/versions",
        &s.admin,
        json!({"content": "port: 7\nmode: safe\n", "format": "yaml", "message": "yaml"}),
    );
    assert_eq!(r.status, 201, "{}", r.text);
    let t = s.post(
        "/api/v1/projects/p/apps/web/envs/development/versions",
        &s.admin,
        json!({"content": "mode = \"safe\"\nport = 7\n", "format": "toml", "message": "toml"}),
    );
    assert_eq!(t.status, 409, "same content in another format is not a change: {}", t.text);
    let dup = s.post(
        "/api/v1/projects/p/apps/web/envs/development/versions",
        &s.admin,
        json!({"content": "port: 7\nport: 8\n", "format": "yaml", "message": "dup"}),
    );
    assert_eq!(dup.status, 422);
}

#[test]
fn long_poll_wakes_on_publish() {
    let s = std::sync::Arc::new(Server::start());
    let tok = s.fixture("development");
    let v1 = s.publish("development", json!({"port": 1}), None);
    s.register(&tok, "w");
    let have = v1.body["id"].as_i64();
    let (s2, tok2) = (s.clone(), tok.clone());
    let started = Instant::now();
    let waiter = std::thread::spawn(move || s2.desired(&tok2, "w", have, 30));
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(s.publish("development", json!({"port": 2}), None).status, 201);
    let r = waiter.join().unwrap();
    assert_eq!(r.status, 200, "{}", r.text);
    assert_eq!(r.body["seq"], 2);
    assert!(started.elapsed() < Duration::from_secs(10), "woke after {:?}", started.elapsed());
}

#[test]
fn long_poll_times_out_with_204() {
    let s = Server::start();
    let tok = s.fixture("development");
    let v = s.publish("development", json!({"port": 1}), None);
    s.register(&tok, "w");
    let started = Instant::now();
    let r = s.desired(&tok, "w", v.body["id"].as_i64(), 1);
    assert_eq!(r.status, 204);
    assert!(started.elapsed() >= Duration::from_millis(900));
}

#[test]
fn reports_are_idempotent_monotonic_and_hash_checked() {
    let s = Server::start();
    let tok = s.fixture("development");
    s.publish("development", json!({"port": 1}), None);
    s.register(&tok, "w");
    let d1 = s.desired(&tok, "w", None, 0).body;
    assert_eq!(s.report(&tok, "w", &d1, "confirmed").body["outcome"], "recorded");
    // Duplicate (retry after a lost response).
    let dup = s.report(&tok, "w", &d1, "confirmed");
    assert_eq!(dup.body["outcome"], "duplicate");
    // Late, out-of-order report for an earlier stage.
    let late = s.report(&tok, "w", &d1, "applied");
    assert_eq!(late.body["outcome"], "ignored");
    assert_eq!(late.body["state"], "confirmed");
    // Wrong bytes.
    let mut forged = d1.clone();
    forged["content_hash"] = json!("sha256:0000");
    assert_eq!(s.report(&tok, "w", &forged, "confirmed").status, 409);
    // Unregistered instance.
    assert_eq!(s.report(&tok, "ghost", &d1, "confirmed").status, 409);

    // Every report is in the history, including the duplicate and the ignored one.
    let id = s.consumers("development")["consumers"][0]["id"].as_i64().unwrap();
    let detail = s.get(&format!("/api/v1/projects/p/apps/web/envs/development/consumers/{id}"), &s.admin).body;
    let outcomes: Vec<&str> = detail["events"].as_array().unwrap().iter().map(|e| e["outcome"].as_str().unwrap()).collect();
    assert_eq!(outcomes, ["ignored", "duplicate", "recorded"]);
}

#[test]
fn old_version_reported_after_newer_does_not_move_running_back() {
    let s = Server::start();
    let tok = s.fixture("development");
    s.publish("development", json!({"port": 1}), None);
    s.register(&tok, "w");
    let d1 = s.desired(&tok, "w", None, 0).body;
    s.publish("development", json!({"port": 2}), None);
    let d2 = s.desired(&tok, "w", d1["version_id"].as_i64(), 0).body;
    assert_eq!(d2["seq"], 2);
    s.report(&tok, "w", &d2, "applied");
    s.report(&tok, "w", &d1, "applied"); // delayed report from earlier
    assert_eq!(s.consumers("development")["consumers"][0]["running_seq"], 2);
    // v2 fails after applying: the instance is back on v1, which it last ran.
    s.report(&tok, "w", &d2, "failed");
    let c = s.consumers("development");
    assert_eq!(c["consumers"][0]["running_seq"], 1);
    assert_eq!(c["consumers"][0]["head_state"], "failed");
}

#[test]
fn retrieved_but_never_applied_and_rejected_are_visible() {
    let s = Server::start();
    let tok = s.fixture("development");
    s.publish("development", json!({"port": 1}), None);
    for i in ["a", "b", "c"] {
        s.register(&tok, i);
    }
    let d = s.desired(&tok, "a", None, 0).body;
    s.report(&tok, "a", &d, "delivered");
    s.report(&tok, "b", &d, "rejected");
    let c = s.consumers("development");
    let states = &c["summary"]["states"];
    assert_eq!(states["delivered"], 1);
    assert_eq!(states["rejected"], 1);
    assert_eq!(states["pending"], 1);
    let rejected = s.get("/api/v1/projects/p/apps/web/envs/development/consumers?state=rejected", &s.admin);
    let list = rejected.body["consumers"].as_array().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["instance_id"], "b");
    assert_eq!(list[0]["head_reason"], "test");
}

#[test]
fn reconnect_after_several_updates_converges_to_latest() {
    let s = Server::start();
    let tok = s.fixture("development");
    s.publish("development", json!({"port": 1}), None);
    s.register(&tok, "w");
    let d1 = s.desired(&tok, "w", None, 0).body;
    s.report(&tok, "w", &d1, "confirmed");
    for p in 2..=5 {
        s.publish("development", json!({"port": p}), None);
    }
    let d = s.desired(&tok, "w", d1["version_id"].as_i64(), 0).body;
    assert_eq!(d["seq"], 5, "intermediate versions are skipped");
    assert_eq!(d["document"]["port"], 5);
}

#[test]
fn rollback_publishes_a_new_version_with_old_content() {
    let s = Server::start();
    let tok = s.fixture("development");
    s.publish("development", json!({"port": 1}), None);
    let v2 = s.publish("development", json!({"port": 2}), None);
    s.register(&tok, "w");
    let d2 = s.desired(&tok, "w", None, 0).body;
    let r = s.post(
        "/api/v1/projects/p/apps/web/envs/development/rollback",
        &s.admin,
        json!({"to_seq": 1, "message": "bad port", "expected_seq": v2.body["seq"]}),
    );
    assert_eq!(r.status, 201, "{}", r.text);
    assert_eq!(r.body["seq"], 3);
    assert_eq!(r.body["rollback_of_seq"], 1);
    // Consumers holding v2 are told to move to v3, even though v3's bytes equal v1's.
    let d3 = s.desired(&tok, "w", d2["version_id"].as_i64(), 0);
    assert_eq!(d3.status, 200);
    assert_eq!(d3.body["seq"], 3);
    assert_eq!(d3.body["document"]["port"], 1);
    // Already current.
    let again = s.post("/api/v1/projects/p/apps/web/envs/development/rollback", &s.admin, json!({"to_seq": 3, "message": "x"}));
    assert_eq!(again.status, 409);
    // History is intact.
    let h = s.get("/api/v1/projects/p/apps/web/envs/development/versions", &s.admin);
    let seqs: Vec<i64> = h.body["versions"].as_array().unwrap().iter().map(|v| v["seq"].as_i64().unwrap()).collect();
    assert_eq!(seqs, [3, 2, 1]);
}

#[test]
fn diffs_mask_secret_references() {
    let s = Server::start();
    s.fixture("development");
    s.publish("development", json!({"port": 1, "db_password": "secret://vault/a"}), None);
    s.publish("development", json!({"port": 2, "db_password": "secret://vault/b"}), None);
    let d = s.get("/api/v1/projects/p/apps/web/envs/development/diff", &s.admin);
    assert_eq!(d.status, 200, "{}", d.text);
    assert!(!d.text.contains("vault/a") && !d.text.contains("vault/b"), "{}", d.text);
    let changes = d.body["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 2);
    s.publish("staging", json!({"port": 3}), None);
    let e = s.get("/api/v1/projects/p/apps/web/diff?from_env=development&to_env=staging", &s.admin);
    assert_eq!(e.status, 200, "{}", e.text);
}

#[test]
fn access_control_across_projects_and_roles() {
    let s = Server::start();
    let tok = s.fixture("development");
    s.post("/api/v1/projects", &s.admin, json!({"slug": "other"}));
    for u in ["vic", "mae", "ann"] {
        assert_eq!(s.post("/api/v1/users", &s.admin, json!({"username": u, "password": PASSWORD})).status, 201);
    }
    let token_for = |u: &str| -> String {
        // Users get their tokens by logging in; tests take the offline path.
        let db = tallyset_server::Db::open(s.dir.path()).unwrap();
        tallyset_server::admin::issue_token(&db, u, "t").unwrap()
    };
    let (vic, mae, ann) = (token_for("vic"), token_for("mae"), token_for("ann"));
    for (u, role) in [("vic", "viewer"), ("mae", "maintainer"), ("ann", "approver")] {
        assert_eq!(s.req("PUT", &format!("/api/v1/projects/p/members/{u}"), Some(&s.admin), Some(json!({"role": role}))).status, 204);
    }
    let publish = |t: &str, env: &str, port: i64| {
        s.post(
            &format!("/api/v1/projects/p/apps/web/envs/{env}/versions"),
            t,
            json!({"content": json!({"port": port}).to_string(), "message": "m"}),
        )
        .status
    };
    assert_eq!(publish(&vic, "development", 1), 403);
    assert_eq!(publish(&mae, "development", 2), 201);
    assert_eq!(publish(&mae, "production", 3), 403, "production is protected");
    assert_eq!(publish(&ann, "production", 4), 201);
    // A protected environment's consumer tokens are the approver's to mint and to revoke.
    let mint = |t: &str, env: &str| s.post(&format!("/api/v1/projects/p/apps/web/envs/{env}/tokens"), t, json!({"name": "fleet"}));
    assert_eq!(mint(&mae, "development").status, 201);
    assert_eq!(mint(&mae, "production").status, 403);
    let prod = mint(&ann, "production");
    assert_eq!(prod.status, 201, "{}", prod.text);
    let revoke = |t: &str| s.req("DELETE", &format!("/api/v1/projects/p/consumer-tokens/{}", prod.body["id"]), Some(t), None).status;
    assert_eq!(revoke(&mae), 403);
    assert_eq!(revoke(&ann), 204);
    // No membership reads as absence, not denial.
    assert_eq!(s.get("/api/v1/projects/other", &vic).status, 404);
    assert_eq!(s.get("/api/v1/projects/nope", &vic).status, 404);
    let projects = s.get("/api/v1/projects", &vic);
    assert_eq!(projects.body["projects"].as_array().unwrap().len(), 1);
    // Admin-only surfaces.
    assert_eq!(s.get("/api/v1/users", &mae).status, 403);
    assert_eq!(s.get("/metrics", &mae).status, 403);
    assert_eq!(s.get("/metrics", &s.admin).status, 200);
    // Consumer tokens are not user tokens and vice versa.
    assert_eq!(s.get("/api/v1/projects", &tok).status, 401);
    assert_eq!(s.req("GET", "/dist/v1/desired?instance=x", Some(&mae), None).status, 401);
    assert_eq!(s.get("/api/v1/projects", "tsp_0000").status, 401);
    assert_eq!(s.req("GET", "/api/v1/projects", None, None).status, 401);
}

#[test]
fn consumer_tokens_are_scoped_and_revocable() {
    let s = Server::start();
    let dev = s.fixture("development");
    let prod = s.consumer_token("production");
    s.publish("development", json!({"port": 1}), None);
    s.register(&dev, "w");
    s.register(&prod, "w");
    // The production token sees production, where nothing is published.
    assert_eq!(s.desired(&prod, "w", None, 0).status, 204);
    assert_eq!(s.desired(&dev, "w", None, 0).status, 200);
    // A development version cannot be reported through the production token.
    let d = s.desired(&dev, "w", None, 0).body;
    assert_eq!(s.report(&prod, "w", &d, "confirmed").status, 404);
    let tokens = s.get("/api/v1/projects/p/apps/web/envs/development/tokens", &s.admin);
    let id = tokens.body["tokens"][0]["id"].as_i64().unwrap();
    assert!(!tokens.text.contains(&dev), "token listings never contain the token");
    assert_eq!(s.req("DELETE", &format!("/api/v1/projects/p/consumer-tokens/{id}"), Some(&s.admin), None).status, 204);
    assert_eq!(s.desired(&dev, "w", None, 0).status, 401);
}

#[test]
fn sessions_need_csrf_for_writes_and_end_on_logout() {
    let s = Server::start();
    let bad = s.req("POST", "/api/v1/session", None, Some(json!({"username": "admin", "password": "wrong password!!"})));
    assert_eq!(bad.status, 401);
    let r = s.req("POST", "/api/v1/session", None, Some(json!({"username": "admin", "password": PASSWORD})));
    assert_eq!(r.status, 200, "{}", r.text);
    let set = r.header("set-cookie").unwrap().to_string();
    for attr in ["HttpOnly", "Secure", "SameSite=Strict", "Path=/"] {
        assert!(set.contains(attr), "{set}");
    }
    let cookie = set.split(';').next().unwrap().to_string();
    let csrf = r.body["csrf"].as_str().unwrap().to_string();
    let h = [("cookie", cookie.as_str())];
    assert_eq!(s.req_h("GET", "/api/v1/projects", None, None, &h).status, 200);
    assert_eq!(s.req_h("POST", "/api/v1/projects", None, Some(json!({"slug": "x"})), &h).status, 403);
    let hc = [("cookie", cookie.as_str()), ("x-csrf-token", csrf.as_str())];
    assert_eq!(s.req_h("POST", "/api/v1/projects", None, Some(json!({"slug": "x"})), &hc).status, 201);
    assert_eq!(s.req_h("GET", "/api/v1/session", None, None, &h).body["csrf"], csrf);
    assert_eq!(s.req_h("DELETE", "/api/v1/session", None, None, &hc).status, 204);
    assert_eq!(s.req_h("GET", "/api/v1/projects", None, None, &h).status, 401);
}

#[test]
fn login_is_rate_limited_per_user_and_address() {
    let s = Server::start();
    let mut last = 0;
    for _ in 0..12 {
        last = s.req("POST", "/api/v1/session", None, Some(json!({"username": "admin", "password": "wrong password!!"}))).status;
    }
    assert_eq!(last, 429);
    // Failed attempts are in the audit log; a name that is no user is not recorded (it may be a password).
    let login = |u: &str| s.req("POST", "/api/v1/session", None, Some(json!({"username": u, "password": "wrong password!!"}))).status;
    assert_eq!(login("hunter2-typed-in-the-wrong-box"), 401);
    let audit = s.get("/api/v1/audit?limit=200", &s.admin);
    let failed: Vec<&Value> = audit.body["events"].as_array().unwrap().iter().filter(|e| e["action"] == "session.login_failed").collect();
    assert!(failed.iter().any(|e| e["actor"] == "user:admin"), "{}", audit.text);
    assert!(failed.iter().any(|e| e["actor"] == "unknown-user"), "{}", audit.text);
    assert!(!audit.text.contains("hunter2"));
    // Oversized or malformed names are refused without being looked up or stored.
    assert_eq!(login(&"x".repeat(1 << 20)), 401);
    assert_eq!(login("Ünïcode name"), 401);
    // Spraying many names from one address is limited too (invalid names count, and skip the hashing).
    assert!((0..120).map(|i| login(&format!("User-{i}"))).any(|status| status == 429));
}

#[test]
fn a_token_cannot_create_a_longer_lived_token() {
    let s = Server::start();
    let short = s.post("/api/v1/tokens", &s.admin, json!({"name": "ci", "expires_in_days": 1}));
    assert_eq!(short.status, 201, "{}", short.text);
    let short = short.body["token"].as_str().unwrap().to_string();
    let child = s.post("/api/v1/tokens", &short, json!({"name": "forever"}));
    assert_eq!(child.status, 201, "{}", child.text);
    let list = s.get("/api/v1/tokens", &s.admin);
    let expiry = |name: &str| list.body["tokens"].as_array().unwrap().iter().find(|t| t["name"] == name).unwrap()["expires_at"].clone();
    assert!(expiry("ci").is_string());
    assert_eq!(expiry("forever"), expiry("ci"));
    // Revoking a leaked token revokes what it made, and what that made.
    let child = child.body["token"].as_str().unwrap().to_string();
    let grandchild = s.post("/api/v1/tokens", &child, json!({"name": "hidden"}));
    let grandchild = grandchild.body["token"].as_str().unwrap().to_string();
    let id = list.body["tokens"].as_array().unwrap().iter().find(|t| t["name"] == "ci").unwrap()["id"].clone();
    assert_eq!(s.req("DELETE", &format!("/api/v1/tokens/{id}"), Some(&s.admin), None).status, 204);
    assert_eq!(s.get("/api/v1/tokens", &child).status, 401);
    assert_eq!(s.get("/api/v1/tokens", &grandchild).status, 401);
    assert_eq!(s.get("/api/v1/tokens", &s.admin).status, 200, "the admin's own token is not in that line");
}

#[test]
fn a_password_reset_ends_everything_the_old_password_opened() {
    let s = Server::start();
    assert_eq!(s.post("/api/v1/users", &s.admin, json!({"username": "bob", "password": PASSWORD})).status, 201);
    let bob = s.token_for("bob");
    assert_eq!(s.get("/api/v1/projects", &bob).status, 200);
    let reset = s.req("PATCH", "/api/v1/users/bob", Some(&s.admin), Some(json!({"password": "a brand new password"})));
    assert_eq!(reset.status, 204, "{}", reset.text);
    assert_eq!(s.get("/api/v1/projects", &bob).status, 401);
}

#[test]
fn a_consumer_token_cannot_flood_an_environment_with_instances() {
    let s = Server::start_with(tallyset_server::Settings { max_instances: 2, ..Default::default() });
    let tok = s.fixture("development");
    s.register(&tok, "a");
    s.register(&tok, "b");
    let third = s.post("/dist/v1/register", &tok, json!({"instance_id": "c"}));
    assert_eq!((third.status, third.body["error"]["code"].as_str()), (409, Some("instance_limit")), "{}", third.text);
    s.register(&tok, "a"); // a known instance comes back as usual
    // Text that reaches operators' terminals carries no escape sequences.
    let bad = s.post("/dist/v1/register", &tok, json!({"instance_id": "a", "labels": {"zone": "\u{1b}[2J"}}));
    assert_eq!(bad.status, 422, "{}", bad.text);
    assert_eq!(s.publish("development", json!({"port": 8080}), Some(0)).status, 201);
    let d = s.desired(&tok, "a", None, 0).body;
    let r = s.post(
        "/dist/v1/report",
        &tok,
        json!({"instance_id": "a", "version_id": d["version_id"], "content_hash": d["content_hash"], "state": "failed", "reason": "boom\u{1b}[31m\nline two"}),
    );
    assert_eq!(r.status, 200, "{}", r.text);
    let list = s.consumers("development");
    let a = list["consumers"].as_array().unwrap().iter().find(|c| c["instance_id"] == "a").unwrap().clone();
    assert_eq!(a["head_reason"], "boom[31m\nline two", "{a}");
}

#[test]
fn security_headers_are_set() {
    let s = Server::start();
    let r = s.req("GET", "/healthz", None, None);
    assert_eq!(r.status, 200);
    assert_eq!(r.header("x-content-type-options"), Some("nosniff"));
    assert_eq!(r.header("x-frame-options"), Some("DENY"));
    assert!(r.header("content-security-policy").unwrap().contains("default-src 'self'"));
}

#[test]
fn audit_records_who_did_what() {
    let s = Server::start();
    s.fixture("development");
    s.publish("development", json!({"port": 1}), None);
    let a = s.get("/api/v1/projects/p/audit", &s.admin);
    let actions: Vec<&str> = a.body["events"].as_array().unwrap().iter().map(|e| e["action"].as_str().unwrap()).collect();
    for want in ["project.created", "application.created", "schema.pushed", "consumer_token.created", "version.published"] {
        assert!(actions.contains(&want), "{actions:?}");
    }
    assert!(a.body["events"].as_array().unwrap().iter().all(|e| e["actor"] == "user:admin"));

    // Export: oldest first after a cursor, in pages, resumable from the last id seen.
    let ids = |r: &common::Resp| r.body["events"].as_array().unwrap().iter().map(|e| e["id"].as_i64().unwrap()).collect::<Vec<_>>();
    let newest_first = ids(&a);
    let mut exported = Vec::new();
    let mut after = 0;
    loop {
        let page = ids(&s.get(&format!("/api/v1/projects/p/audit?after={after}&limit=2"), &s.admin));
        let Some(&last) = page.last() else { break };
        exported.extend(page);
        after = last;
    }
    assert_eq!(exported, newest_first.into_iter().rev().collect::<Vec<_>>());
    assert_eq!(s.get("/api/v1/audit?after=1&before=9", &s.admin).status, 422);
}

#[test]
fn state_survives_a_restart() {
    let s = Server::start();
    let tok = s.fixture("development");
    s.publish("development", json!({"port": 1}), None);
    s.register(&tok, "w");
    let d = s.desired(&tok, "w", None, 0).body;
    s.report(&tok, "w", &d, "applied");
    let dir = s.dir.path().to_path_buf();
    // A second server on the same data directory (the first one's connection is still open,
    // as after a crash with WAL): everything committed is there.
    let db = tallyset_server::Db::open(&dir).unwrap();
    let state: String = db.with(|c| c.query_row("SELECT state FROM adoptions", [], |r| r.get(0))).unwrap();
    assert_eq!(state, "applied");
}
