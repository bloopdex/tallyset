//! The fixture corpus (tests/fixtures): every document in `valid/` validates against `schema.json`;
//! every document in `invalid/` fails at exactly the fields its `.expect` file lists, one JSON
//! pointer per line (an empty line is the document root), and no message repeats a value.
//! Add a fixture with each bug found in parsing or validation.

use std::collections::BTreeSet;
use std::path::Path;
use tallyset_core::document::{Format, parse};
use tallyset_core::schema::Schema;

fn fixtures(dir: &str) -> Vec<std::path::PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(dir);
    let mut files: Vec<_> =
        std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|e| e != "expect")).collect();
    files.sort();
    files
}

fn load(path: &Path) -> serde_json::Value {
    let bytes = std::fs::read(path).unwrap();
    let format = Format::from_path(&path.to_string_lossy()).expect("a known extension");
    parse(&bytes, format).unwrap_or_else(|e| panic!("{}: {e}", path.display())).value
}

fn schema() -> Schema {
    let raw = std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/schema.json")).unwrap();
    Schema::compile(&serde_json::from_slice(&raw).unwrap()).unwrap()
}

#[test]
fn valid_fixtures_validate() {
    let s = schema();
    let files = fixtures("valid");
    assert!(files.len() >= 4);
    for f in files {
        let doc = load(&f);
        let r = s.validate(&doc);
        assert!(r.is_valid(), "{}: {:?}", f.display(), r.violations);
    }
}

#[test]
fn invalid_fixtures_fail_where_expected_without_echoing_values() {
    let s = schema();
    let files = fixtures("invalid");
    assert!(files.len() >= 6);
    for f in files {
        let doc = load(&f);
        let expect: BTreeSet<String> = std::fs::read_to_string(f.with_extension("expect")).unwrap().lines().map(str::to_string).collect();
        let r = s.validate(&doc);
        let got: BTreeSet<String> = r.violations.iter().map(|v| v.pointer.clone()).collect();
        assert_eq!(got, expect, "{}: {:?}", f.display(), r.violations);
        // Values from the document never appear in a message (keys and enum options may).
        for v in &r.violations {
            for value in strings(&doc).into_iter().filter(|s| s.len() > 3) {
                assert!(!v.message.contains(value), "{}: message repeats {value:?}: {}", f.display(), v.message);
            }
        }
    }
}

fn strings(v: &serde_json::Value) -> Vec<&str> {
    match v {
        serde_json::Value::String(s) => vec![s.as_str()],
        serde_json::Value::Array(a) => a.iter().flat_map(strings).collect(),
        serde_json::Value::Object(m) => m.values().flat_map(strings).collect(),
        _ => vec![],
    }
}
