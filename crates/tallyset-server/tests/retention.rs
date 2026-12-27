//! Retention (ADR-009) through the HTTP API.

mod common;

use common::Server;
use serde_json::json;
use tallyset_server::Db;

const OLD: &str = "2020-01-01T00:00:00.000000Z";

#[test]
fn pruning_removes_old_adoption_history_and_long_gone_instances_only() {
    let s = Server::start();
    let tok = s.fixture("development");
    assert_eq!(s.publish("development", json!({"port": 1}), None).status, 201);
    s.register(&tok, "live");
    let d = s.desired(&tok, "live", None, 0).body;
    for state in ["delivered", "applied", "confirmed"] {
        assert_eq!(s.report(&tok, "live", &d, state).status, 200);
    }
    // History from years ago: an instance gone since, and old reports from the live one.
    let db = Db::open(s.dir.path()).unwrap();
    db.with(|c| {
        let (app, env, live, version): (i64, i64, i64, i64) = c
            .query_row("SELECT application_id, environment_id, id, running_version_id FROM consumers WHERE instance_id = 'live'", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .unwrap();
        c.execute(
            "INSERT INTO consumers (application_id, environment_id, instance_id, first_seen, last_seen) VALUES (?1, ?2, 'gone', ?3, ?3)",
            rusqlite::params![app, env, OLD],
        )
        .unwrap();
        let gone = c.last_insert_rowid();
        c.execute(
            "INSERT INTO adoptions (consumer_id, version_id, state, updated_at) VALUES (?1, ?2, 'confirmed', ?3)",
            rusqlite::params![gone, version, OLD],
        )
        .unwrap();
        for consumer in [gone, live] {
            c.execute(
                "INSERT INTO adoption_events (consumer_id, version_id, state, outcome, at) VALUES (?1, ?2, 'confirmed', 'recorded', ?3)",
                rusqlite::params![consumer, version, OLD],
            )
            .unwrap();
        }
    });
    let count = |sql: &str| db.with(|c| c.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap());
    let events = count("SELECT COUNT(*) FROM adoption_events");

    // Refused: not an administrator, or too short a period.
    assert_eq!(s.post("/api/v1/users", &s.admin, json!({"username": "mae", "password": "a long enough password"})).status, 201);
    assert_eq!(s.post("/api/v1/admin/prune", &s.token_for("mae"), json!({"older_than_days": 90})).status, 403);
    assert_eq!(s.post("/api/v1/admin/prune", &s.admin, json!({"older_than_days": 7})).status, 422);

    // A dry run counts and changes nothing.
    let dry = s.post("/api/v1/admin/prune", &s.admin, json!({"older_than_days": 90, "dry_run": true}));
    assert_eq!(dry.status, 200, "{}", dry.text);
    assert_eq!((dry.body["adoption_events"].as_i64(), dry.body["consumers"].as_i64()), (Some(2), Some(1)), "{}", dry.text);
    assert_eq!(count("SELECT COUNT(*) FROM adoption_events"), events);

    let run = s.post("/api/v1/admin/prune", &s.admin, json!({"older_than_days": 90}));
    assert_eq!(run.status, 200, "{}", run.text);
    assert_eq!(count("SELECT COUNT(*) FROM adoption_events"), events - 2);
    let consumers = s.consumers("development");
    let names: Vec<&str> = consumers["consumers"].as_array().unwrap().iter().map(|c| c["instance_id"].as_str().unwrap()).collect();
    assert_eq!(names, ["live"]);
    assert_eq!(consumers["consumers"][0]["head_state"], "confirmed", "current state is not history");
    let audit = s.get("/api/v1/audit", &s.admin).body;
    assert_eq!(audit["events"][0]["action"], "retention.pruned");
    assert_eq!(count("SELECT COUNT(*) FROM retention_runs"), 1);
    // Nothing left to prune.
    let again = s.post("/api/v1/admin/prune", &s.admin, json!({"older_than_days": 90}));
    assert_eq!((again.body["adoption_events"].as_i64(), again.body["consumers"].as_i64()), (Some(0), Some(0)));
}
