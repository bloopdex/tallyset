//! Immutable tables are append-only: no statement in the server updates or deletes them, except
//! retention (ADR-009), which the database itself bounds by a recorded cutoff.

#[test]
fn immutable_tables_are_never_updated_or_deleted() {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut offenders = Vec::new();
    for entry in std::fs::read_dir(&src).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "rs") {
            let mut text = std::fs::read_to_string(&path).unwrap().to_uppercase();
            if path.ends_with("retention.rs") {
                // The one exception: allowed by the trigger only before a recorded retention run's cutoff.
                text = text.replacen("DELETE FROM ADOPTION_EVENTS WHERE AT < ?1", "", 1);
            }
            for table in ["VERSIONS", "SCHEMA_VERSIONS", "AUDIT_EVENTS", "ADOPTION_EVENTS", "ROLLOUT_EVENTS", "RETENTION_RUNS"] {
                for verb in [
                    format!("UPDATE {table} "),
                    format!("DELETE FROM {table} "),
                    format!("UPDATE {table}\n"),
                    format!("DELETE FROM {table}\n"),
                ] {
                    if text.contains(&verb) {
                        offenders.push(format!("{}: {}", path.display(), verb.trim()));
                    }
                }
            }
        }
    }
    assert!(offenders.is_empty(), "{offenders:?}");
}

#[test]
fn the_database_refuses_to_rewrite_history() {
    let dir = tempfile::tempdir().unwrap();
    let db = tallyset_server::db::Db::open(dir.path()).unwrap();
    db.with(|c| {
        c.execute("INSERT INTO audit_events (at, actor, action, target, details) VALUES ('t', 'a', 'x', 'y', '{}')", []).unwrap();
        let update = c.execute("UPDATE audit_events SET actor = 'b'", []).unwrap_err().to_string();
        assert!(update.contains("append-only"), "{update}");
        let delete = c.execute("DELETE FROM audit_events", []).unwrap_err().to_string();
        assert!(delete.contains("append-only"), "{delete}");
        for table in ["versions", "schema_versions", "adoption_events", "rollout_events", "retention_runs"] {
            let n: i64 =
                c.query_row("SELECT count(*) FROM sqlite_master WHERE type = 'trigger' AND tbl_name = ?1", [table], |r| r.get(0)).unwrap();
            assert_eq!(n, 2, "{table}");
        }
    });
}

#[test]
fn adoption_history_can_only_be_pruned_before_a_recorded_cutoff() {
    let dir = tempfile::tempdir().unwrap();
    let db = tallyset_server::db::Db::open(dir.path()).unwrap();
    db.with(|c| {
        // The trigger is under test here, not the foreign keys.
        c.execute_batch("PRAGMA foreign_keys = OFF;").unwrap();
        for at in ["2020-01-01T00:00:00.000000Z", "2024-01-01T00:00:00.000000Z"] {
            c.execute(
                "INSERT INTO adoption_events (consumer_id, version_id, state, outcome, at) VALUES (1, 1, 'delivered', 'recorded', ?1)",
                [at],
            )
            .unwrap();
        }
        let refused = |sql: &str| c.execute(sql, []).unwrap_err().to_string();
        assert!(refused("DELETE FROM adoption_events").contains("append-only"), "no recorded run: nothing goes");
        c.execute(
            "INSERT INTO retention_runs (at, actor, cutoff, adoption_events, consumers)
             VALUES ('2025-01-01T00:00:00.000000Z', 'user:admin', '2022-01-01T00:00:00.000000Z', 1, 0)",
            [],
        )
        .unwrap();
        assert!(refused("DELETE FROM adoption_events").contains("append-only"), "nothing after the cutoff goes");
        assert_eq!(c.execute("DELETE FROM adoption_events WHERE at < '2022-01-01T00:00:00.000000Z'", []).unwrap(), 1);
        assert!(refused("UPDATE retention_runs SET cutoff = '2030-01-01'").contains("append-only"));
        let future =
            "INSERT INTO retention_runs (at, actor, cutoff, adoption_events, consumers) VALUES ('2025-01-01', 'x', '2030-01-01', 0, 0)";
        assert!(c.execute(future, []).is_err(), "a cutoff after the run");
    });
}
