//! Compatibility (ADR-002) and promotion over HTTP.

mod common;

use common::{Server, schema};
use serde_json::{Value, json};

fn push_schema(s: &Server, schema: Value) -> common::Resp {
    s.post("/api/v1/projects/p/apps/web/schemas", &s.admin, json!({"schema": schema, "message": "next"}))
}

#[test]
fn publishing_is_checked_against_the_schemas_running_consumers_declared() {
    let s = Server::start();
    let tok = s.fixture("development");
    assert_eq!(s.publish("development", json!({"port": 80, "mode": "safe"}), Some(0)).status, 201);
    s.register(&tok, "old-build"); // declares schema version 1

    // Schema 2 adds a field; documents using it would be refused by builds on schema 1.
    let mut v2 = schema();
    v2["properties"]["region"] = json!({"type": "string"});
    let pushed = push_schema(&s, v2);
    assert_eq!(pushed.status, 201, "{}", pushed.text);
    assert_eq!(pushed.body["impact"]["verdict"], "compatible", "{}", pushed.text);
    assert_eq!(pushed.body["impact"]["environments"][0]["valid"], true);

    let doc = json!({"port": 80, "mode": "safe", "region": "eu"});
    let v = s.post("/api/v1/projects/p/apps/web/validate", &s.admin, json!({"content": doc.to_string(), "environment": "development"}));
    assert_eq!(v.body["valid"], true, "valid under the latest schema: {}", v.text);
    assert_eq!(v.body["consumer_checks"][0]["schema_version"], 1);
    assert_eq!(v.body["consumer_checks"][0]["consumers"], 1);
    assert_eq!(v.body["consumer_checks"][0]["instances"], json!(["old-build"]), "names the instances concerned");
    assert_eq!(v.body["consumer_checks"][0]["compatible"], false);

    let refused = s.publish("development", doc.clone(), Some(1));
    assert_eq!(refused.status, 409, "{}", refused.text);
    assert_eq!(refused.body["error"]["code"], "incompatible_consumers");
    let violation = &refused.body["error"]["details"]["consumer_checks"][0]["report"]["violations"][0];
    assert_eq!(violation["keyword"], "additionalProperties");
    assert!(violation["message"].as_str().unwrap().contains("region"), "{violation}");

    let mut forced = json!({"content": doc.to_string(), "message": "region", "expected_seq": 1, "force": true});
    let r = s.post("/api/v1/projects/p/apps/web/envs/development/versions", &s.admin, forced.take());
    assert_eq!(r.status, 201, "{}", r.text);
    assert_eq!(r.body["consumer_checks"][0]["compatible"], false);
    let audit = s.get("/api/v1/projects/p/audit", &s.admin);
    assert!(audit.text.contains("forced_incompatible") && audit.text.contains("[1]"), "{}", audit.text);

    // Once the instance runs a build for schema 2, nothing is in the way.
    let r = s.post("/dist/v1/register", &tok, json!({"instance_id": "old-build", "schema_version": 2}));
    assert_eq!(r.status, 200);
    assert_eq!(s.publish("development", json!({"port": 81, "mode": "safe", "region": "eu"}), Some(2)).status, 201);
}

#[test]
fn schema_changes_are_explained_and_checked_against_current_documents() {
    let s = Server::start();
    s.fixture("development");
    assert_eq!(s.publish("development", json!({"port": 8080}), None).status, 201);
    assert_eq!(s.publish("production", json!({"port": 443, "mode": "fast"}), None).status, 201);

    // Dropping "fast" breaks production's current document, not development's.
    let mut next = schema();
    next["properties"]["mode"]["enum"] = json!(["safe"]);
    next["properties"]["port"]["maximum"] = json!(9000);
    let check = s.post("/api/v1/projects/p/apps/web/schemas/check", &s.admin, json!({"schema": next}));
    assert_eq!(check.status, 200, "{}", check.text);
    assert_eq!(check.body["verdict"], "breaking");
    assert_eq!(check.body["compared_to"], 1);
    let pointers: Vec<&str> = check.body["changes"].as_array().unwrap().iter().map(|c| c["pointer"].as_str().unwrap()).collect();
    assert_eq!(pointers, ["/properties/mode/enum", "/properties/port/maximum"]);
    let envs = check.body["environments"].as_array().unwrap();
    let valid = |e: &str| envs.iter().find(|x| x["environment"] == e).unwrap()["valid"].clone();
    assert_eq!(valid("development"), true);
    assert_eq!(valid("production"), false);
    // Checking stored nothing.
    assert_eq!(s.get("/api/v1/projects/p/apps/web/schemas", &s.admin).body["schemas"].as_array().unwrap().len(), 1);

    assert_eq!(push_schema(&s, next).status, 201);
    let v2 = s.get("/api/v1/projects/p/apps/web/schemas/2", &s.admin);
    assert_eq!(v2.body["compatibility"]["compared_to"], 1);
    assert_eq!(v2.body["compatibility"]["verdict"], "breaking");
    assert!(s.get("/api/v1/projects/p/apps/web/schemas/1", &s.admin).body.get("compatibility").is_none());
}

#[test]
fn promotion_carries_shared_fields_and_keeps_environment_ones() {
    let s = Server::start();
    s.fixture("staging");
    let mut scoped = schema();
    scoped["properties"]["url"] = json!({"type": "string", "x-tallyset-scope": "environment"});
    assert_eq!(push_schema(&s, scoped).status, 201);
    assert_eq!(s.publish("production", json!({"port": 443, "mode": "safe", "url": "https://prod"}), None).status, 201);
    assert_eq!(s.publish("staging", json!({"port": 8443, "mode": "fast", "url": "https://staging"}), None).status, 201);

    let base = "/api/v1/projects/p/apps/web/envs/production/promote";
    let preview = s.get(&format!("{base}?from=staging"), &s.admin);
    assert_eq!(preview.status, 200, "{}", preview.text);
    assert_eq!(preview.body["valid"], true);
    assert_eq!(preview.body["kept"], json!(["/url"]));
    let changed: Vec<&str> = preview.body["changes"].as_array().unwrap().iter().map(|c| c["pointer"].as_str().unwrap()).collect();
    assert_eq!(changed, ["/mode", "/port"]);

    // production is protected: a maintainer cannot promote into it.
    assert_eq!(s.post("/api/v1/users", &s.admin, json!({"username": "mia", "password": common::PASSWORD})).status, 201);
    assert_eq!(s.req("PUT", "/api/v1/projects/p/members/mia", Some(&s.admin), Some(json!({"role": "maintainer"}))).status, 204);
    let mia = s.token_for("mia");
    let denied = s.post(base, &mia, json!({"from": "staging", "message": "ship"}));
    assert_eq!(denied.status, 403, "{}", denied.text);

    // Pinned to the source version that was reviewed: staging has moved on from #0.
    let moved = s.post(base, &s.admin, json!({"from": "staging", "message": "ship", "expected_source_seq": 0}));
    assert_eq!(moved.status, 409, "{}", moved.text);
    assert_eq!(moved.body["error"]["code"], "source_moved");
    assert_eq!(moved.body["error"]["details"]["actual_source_seq"], 1);

    let r = s.post(base, &s.admin, json!({"from": "staging", "message": "ship", "expected_seq": 1, "expected_source_seq": 1}));
    assert_eq!(r.status, 201, "{}", r.text);
    assert_eq!(r.body["promoted_from"]["environment"], "staging");
    let shown = s.get("/api/v1/projects/p/apps/web/envs/production/versions/2?document=true", &s.admin);
    assert_eq!(shown.body["document"], json!({"port": 8443, "mode": "fast", "url": "https://prod"}), "{}", shown.text);
    // Promoting again changes nothing.
    let again = s.post(base, &s.admin, json!({"from": "staging", "message": "again"}));
    assert_eq!(again.status, 409);
    assert_eq!(again.body["error"]["code"], "unchanged");
    assert!(s.get("/api/v1/projects/p/audit", &s.admin).text.contains("version.promoted"));
    // From an environment with nothing published.
    let none = s.get("/api/v1/projects/p/apps/web/envs/staging/promote?from=development", &s.admin);
    assert_eq!(none.status, 409, "{}", none.text);

    // Promotion validates against the source version's schema. Production keeps its own `url`, which
    // predates a stricter rule: refused, and the error carries the report, not the values.
    assert_eq!(s.publish("production", json!({"port": 8443, "mode": "fast", "url": "http://prod-insecure"}), None).status, 201);
    let mut strict = schema();
    strict["properties"]["url"] = json!({"type": "string", "x-tallyset-scope": "environment", "pattern": "^https://"});
    assert_eq!(push_schema(&s, strict).status, 201);
    assert_eq!(s.publish("staging", json!({"port": 9000, "mode": "fast", "url": "https://staging"}), None).status, 201);
    let invalid = s.post(base, &s.admin, json!({"from": "staging", "message": "x"}));
    assert_eq!(invalid.status, 422, "{}", invalid.text);
    assert_eq!(invalid.body["error"]["details"]["report"]["violations"][0]["pointer"], "/url");
    assert!(invalid.body["error"]["details"].get("changes").is_none());
    assert!(!invalid.text.contains("prod-insecure") && !invalid.text.contains("9000"), "no values: {}", invalid.text);
}
