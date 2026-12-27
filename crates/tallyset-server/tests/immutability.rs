//! Immutable tables are append-only: no statement in the server updates or deletes them.

#[test]
fn immutable_tables_are_never_updated_or_deleted() {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut offenders = Vec::new();
    for entry in std::fs::read_dir(&src).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "rs") {
            let text = std::fs::read_to_string(&path).unwrap().to_uppercase();
            for table in ["VERSIONS", "SCHEMA_VERSIONS", "AUDIT_EVENTS", "ADOPTION_EVENTS"] {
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
