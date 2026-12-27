//! Hostile and random input: refused with an error, never a crash or a hang.

use proptest::prelude::*;
use serde_json::Value;
use std::time::{Duration, Instant};
use tallyset_core::compat::{Verdict, compare, verdict};
use tallyset_core::diff::diff;
use tallyset_core::document::{Format, MAX_DOCUMENT_BYTES, parse};
use tallyset_core::schema::Schema;

fn refused(name: &str, bytes: &[u8], format: Format) {
    let t = Instant::now();
    let r = parse(bytes, format);
    assert!(r.is_err(), "{name} ({format:?}) was accepted");
    assert!(t.elapsed() < Duration::from_secs(2), "{name} ({format:?}) took {:?}", t.elapsed());
}

#[test]
fn deep_nesting_in_every_format() {
    let n = 100_000;
    refused("deep arrays", format!("{{\"a\":{}{}}}", "[".repeat(n), "]".repeat(n)).as_bytes(), Format::Json);
    refused("deep objects", format!("{}{}", "{\"a\":".repeat(n), "}".repeat(n)).as_bytes(), Format::Json);
    refused("deep flow sequences", format!("a: {}{}", "[".repeat(n), "]".repeat(n)).as_bytes(), Format::Yaml);
    refused("deep flow mappings", format!("a: {}{}", "{b: ".repeat(n), "}".repeat(n)).as_bytes(), Format::Yaml);
    let block: String = (0..2_000).map(|i| format!("{}k:\n", " ".repeat(i))).collect();
    refused("deep block mappings", block.as_bytes(), Format::Yaml);
    refused("deep inline arrays", format!("a = {}{}", "[".repeat(n), "]".repeat(n)).as_bytes(), Format::Toml);
    refused("deep inline tables", format!("a = {}{}", "{b = ".repeat(n), "}".repeat(n)).as_bytes(), Format::Toml);
    // Just past the limit is refused too, not only absurd depths.
    refused("depth 65", format!("{}{}", "{\"a\":".repeat(65), "}".repeat(65)).as_bytes(), Format::Json);
}

#[test]
fn yaml_aliases_cannot_expand_without_bound() {
    let mut doc = String::from("a0: &a0 [x, x, x, x, x, x, x, x, x, x]\n");
    for i in 1..20 {
        let p = i - 1;
        doc.push_str(&format!("a{i}: &a{i} [*a{p}, *a{p}, *a{p}, *a{p}, *a{p}, *a{p}, *a{p}, *a{p}, *a{p}, *a{p}]\n"));
    }
    refused("billion laughs", doc.as_bytes(), Format::Yaml);
}

#[test]
fn duplicate_keys_size_and_encoding() {
    refused("duplicate key", br#"{"a": 1, "a": 2}"#, Format::Json);
    refused("nested duplicate key", b"a:\n  b: 1\n  b: 2\n", Format::Yaml);
    refused("duplicate table", b"[a]\nb = 1\n[a]\nb = 2\n", Format::Toml);
    refused("too large", &vec![b' '; MAX_DOCUMENT_BYTES + 1], Format::Json);
    refused("not UTF-8", b"{\"a\": \"\xff\"}", Format::Json);
    refused("not an object", b"[1, 2]", Format::Json);
    refused("scalar YAML", b"just text", Format::Yaml);
    refused("NaN", b"a = nan\n", Format::Toml);
    refused("infinity", b"a = .inf\n", Format::Yaml);
    refused("huge exponent", br#"{"a": 1e400}"#, Format::Json);
}

fn format(i: u8) -> Format {
    [Format::Json, Format::Yaml, Format::Toml][usize::from(i % 3)]
}

fn json() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        any::<i64>().prop_map(Value::from),
        "[a-z$#/]{0,8}".prop_map(Value::String),
        prop::sample::select(vec!["object", "string", "integer", "array", "number", "boolean", "null"]).prop_map(Value::from),
    ];
    leaf.prop_recursive(5, 64, 6, |inner| {
        let keys = prop::sample::select(vec![
            "type",
            "properties",
            "required",
            "items",
            "enum",
            "const",
            "minimum",
            "maximum",
            "pattern",
            "minLength",
            "maxLength",
            "additionalProperties",
            "$ref",
            "$defs",
            "allOf",
            "anyOf",
            "x-tallyset-secret",
            "x-tallyset-scope",
            "a",
            "b",
        ]);
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..4).prop_map(Value::Array),
            prop::collection::btree_map(keys, inner, 0..5)
                .prop_map(|m| Value::Object(m.into_iter().map(|(k, v)| (k.to_string(), v)).collect())),
        ]
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(3000))]

    #[test]
    fn random_bytes_never_crash_a_parser(bytes in prop::collection::vec(any::<u8>(), 0..512), f in any::<u8>()) {
        let _ = parse(&bytes, format(f));
    }

    #[test]
    fn near_valid_text_never_crashes_and_what_parses_round_trips(text in "[\\[\\]{}:,\"'a-z0-9 \\n=.&*!#|>-]{0,300}", f in any::<u8>()) {
        if let Ok(d) = parse(text.as_bytes(), format(f)) {
            let again = parse(d.canonical.as_bytes(), Format::Json).expect("canonical JSON parses");
            prop_assert_eq!(again.hash, d.hash);
        }
    }

    #[test]
    fn random_schemas_compile_or_are_refused_and_compare_to_themselves_as_unchanged(raw in json(), doc in json()) {
        if let Ok(s) = Schema::compile(&raw) {
            let _ = s.validate(&doc);
            let _ = s.secret_pointers(&doc);
            let _ = s.promote(&doc, Some(&doc));
        }
        let same = compare(&raw, &raw);
        prop_assert!(same.is_empty(), "{same:?}");
        prop_assert_eq!(verdict(&same), Verdict::Compatible);
        let _ = compare(&raw, &doc);
        prop_assert!(diff(&doc, &doc).is_empty());
    }
}

#[test]
fn schemas_never_fetch_remote_or_local_references() {
    for target in ["http://127.0.0.1:9/schema.json", "https://example.com/s.json", "file:///etc/passwd", "file:///C:/Windows/win.ini"] {
        let t = Instant::now();
        let r = Schema::compile(&serde_json::json!({"type": "object", "properties": {"a": {"$ref": target}}}));
        assert!(r.is_err(), "{target} was resolved");
        assert!(t.elapsed() < Duration::from_secs(1), "{target}: {:?}", t.elapsed());
    }
}

#[test]
fn patterns_cannot_backtrack_for_ever() {
    // Without and with features that need a backtracking engine (lookahead, backreferences).
    for pattern in ["^(a+)+$", "^(a|aa)+(?=b)", "^(a+)+\\1$", "^(?!(a+)+$)"] {
        let s =
            Schema::compile(&serde_json::json!({"type": "object", "properties": {"a": {"type": "string", "pattern": pattern}}})).unwrap();
        let t = Instant::now();
        let _ = s.validate(&serde_json::json!({"a": format!("{}!", "a".repeat(64))}));
        assert!(t.elapsed() < Duration::from_secs(1), "{pattern} took {:?}", t.elapsed());
    }
}
