//! Immutable tables are append-only: no statement in the server updates or deletes them.

#[test]
fn immutable_tables_are_never_updated_or_deleted() {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut offenders = Vec::new();
    for entry in std::fs::read_dir(&src).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "rs") {
            let text = std::fs::read_to_string(&path).unwrap().to_uppercase();
            for table in ["VERSIONS", "SCHEMA_VERSIONS", "AUDIT_EVENTS", "ADOPTION_EVENTS", "ROLLOUT_EVENTS"] {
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
        for table in ["versions", "schema_versions", "adoption_events", "rollout_events"] {
            let n: i64 =
                c.query_row("SELECT count(*) FROM sqlite_master WHERE type = 'trigger' AND tbl_name = ?1", [table], |r| r.get(0)).unwrap();
            assert_eq!(n, 2, "{table}");
        }
    });
}
