//! Documents: parse, canonicalize, hash.
//!
//! The canonical form is compact JSON with object keys sorted (serde_json's default map is ordered),
//! so the same configuration written as JSON, YAML or TOML, in any key order, has the same bytes and
//! the same hash. Numbers keep serde_json's formatting (integers as integers, floats as the shortest
//! round-trip form); non-finite floats are rejected. Duplicate keys are rejected in every format.

use serde::de::{self, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Number, Value};
use sha2::{Digest, Sha256};
use std::fmt;

/// Largest accepted document, before parsing.
pub const MAX_DOCUMENT_BYTES: usize = 1024 * 1024;
/// Deepest accepted nesting of objects and arrays.
pub const MAX_DEPTH: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Json,
    Yaml,
    Toml,
}

impl Format {
    /// Format from a file name's extension.
    pub fn from_path(path: &str) -> Option<Format> {
        let lower = path.to_ascii_lowercase();
        if lower.ends_with(".json") {
            Some(Format::Json)
        } else if lower.ends_with(".yaml") || lower.ends_with(".yml") {
            Some(Format::Yaml)
        } else if lower.ends_with(".toml") {
            Some(Format::Toml)
        } else {
            None
        }
    }

    pub fn parse(name: &str) -> Option<Format> {
        match name {
            "json" => Some(Format::Json),
            "yaml" | "yml" => Some(Format::Yaml),
            "toml" => Some(Format::Toml),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DocumentError {
    TooLarge { bytes: usize, limit: usize },
    Syntax { format: Format, message: String },
    TooDeep { limit: usize },
    NotAnObject,
}

impl fmt::Display for DocumentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DocumentError::TooLarge { bytes, limit } => {
                write!(f, "document is {bytes} bytes; the limit is {limit}")
            }
            DocumentError::Syntax { format, message } => {
                write!(f, "{format:?} syntax error: {message}")
            }
            DocumentError::TooDeep { limit } => write!(f, "document nests deeper than {limit} levels"),
            DocumentError::NotAnObject => write!(f, "a configuration document must be an object at the top level"),
        }
    }
}

impl std::error::Error for DocumentError {}

/// A parsed, canonical document and its content hash.
#[derive(Debug, Clone, PartialEq)]
pub struct Document {
    pub value: Value,
    pub canonical: String,
    pub hash: String,
}

impl Document {
    pub fn from_value(value: Value) -> Result<Document, DocumentError> {
        if !value.is_object() {
            return Err(DocumentError::NotAnObject);
        }
        if depth(&value) > MAX_DEPTH {
            return Err(DocumentError::TooDeep { limit: MAX_DEPTH });
        }
        let canonical = serde_json::to_string(&value).expect("a Value always serializes");
        let hash = content_hash(canonical.as_bytes());
        Ok(Document { value, canonical, hash })
    }
}

/// `sha256:<hex>` of the given bytes.
pub fn content_hash(bytes: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

/// Parse a document in the given format into its canonical form.
/// The parser's message and position, without the source excerpt `toml` adds (it would echo values).
fn toml_message(text: &str, e: &toml::de::Error) -> String {
    let at = e.span().map_or(String::new(), |s| {
        let before = text.get(..s.start).unwrap_or(text);
        let line = before.matches('\n').count() + 1;
        let column = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
        format!(" at line {line}, column {column}")
    });
    format!("{}{at}", e.message().trim())
}

pub fn parse(bytes: &[u8], format: Format) -> Result<Document, DocumentError> {
    if bytes.len() > MAX_DOCUMENT_BYTES {
        return Err(DocumentError::TooLarge { bytes: bytes.len(), limit: MAX_DOCUMENT_BYTES });
    }
    let text = std::str::from_utf8(bytes).map_err(|e| DocumentError::Syntax { format, message: format!("not UTF-8: {e}") })?;
    let syntax = |message: String| DocumentError::Syntax { format, message };
    let strict: Strict = match format {
        Format::Json => serde_json::from_str(text).map_err(|e| syntax(e.to_string()))?,
        Format::Yaml => noyalib::from_str_with_config(text, &noyalib::ParserConfig::strict()).map_err(|e| syntax(e.to_string()))?,
        Format::Toml => toml::from_str(text).map_err(|e| syntax(toml_message(text, &e)))?,
    };
    Document::from_value(strict.0)
}

fn depth(v: &Value) -> usize {
    match v {
        Value::Object(m) => 1 + m.values().map(depth).max().unwrap_or(0),
        Value::Array(a) => 1 + a.iter().map(depth).max().unwrap_or(0),
        _ => 0,
    }
}

/// A JSON value deserialized from any serde format, refusing duplicate keys, non-finite floats and
/// non-string keys.
struct Strict(Value);

impl<'de> de::Deserialize<'de> for Strict {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_any(StrictVisitor).map(Strict)
    }
}

struct StrictVisitor;

impl<'de> Visitor<'de> for StrictVisitor {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a configuration value")
    }
    fn visit_bool<E>(self, v: bool) -> Result<Value, E> {
        Ok(Value::Bool(v))
    }
    fn visit_i64<E>(self, v: i64) -> Result<Value, E> {
        Ok(Value::Number(v.into()))
    }
    fn visit_u64<E>(self, v: u64) -> Result<Value, E> {
        Ok(Value::Number(v.into()))
    }
    fn visit_i128<E: de::Error>(self, v: i128) -> Result<Value, E> {
        i64::try_from(v).map(|v| Value::Number(v.into())).map_err(|_| E::custom("integer out of range"))
    }
    fn visit_u128<E: de::Error>(self, v: u128) -> Result<Value, E> {
        u64::try_from(v).map(|v| Value::Number(v.into())).map_err(|_| E::custom("integer out of range"))
    }
    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Value, E> {
        Number::from_f64(v).map(Value::Number).ok_or_else(|| E::custom("non-finite numbers (NaN, infinity) are not allowed"))
    }
    fn visit_str<E>(self, v: &str) -> Result<Value, E> {
        Ok(Value::String(v.to_owned()))
    }
    fn visit_string<E>(self, v: String) -> Result<Value, E> {
        Ok(Value::String(v))
    }
    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_none<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> {
        d.deserialize_any(StrictVisitor)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut out = Vec::new();
        while let Some(Strict(v)) = seq.next_element()? {
            out.push(v);
        }
        Ok(Value::Array(out))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut out = Map::new();
        while let Some(key) = map.next_key::<Key>()? {
            let Strict(v) = map.next_value()?;
            if out.insert(key.0.clone(), v).is_some() {
                return Err(de::Error::custom(format!("duplicate key `{}`", key.0)));
            }
        }
        Ok(Value::Object(out))
    }
}

/// Object keys must be strings (YAML allows other scalars; they are refused, not coerced).
struct Key(String);

impl<'de> de::Deserialize<'de> for Key {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl Visitor<'_> for V {
            type Value = Key;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a string key")
            }
            fn visit_str<E>(self, v: &str) -> Result<Key, E> {
                Ok(Key(v.to_owned()))
            }
            fn visit_string<E>(self, v: String) -> Result<Key, E> {
                Ok(Key(v))
            }
        }
        d.deserialize_str(V)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn syntax_errors_do_not_echo_the_document() {
        let canary = "CANARY-Zq81";
        let cases: [(&[u8], Format); 6] = [
            (b"{\"key\": \"CANARY-Zq81\" oops}", Format::Json),
            (b"key = \"CANARY-Zq81\" oops\n", Format::Toml),
            (b"key = CANARY-Zq81\n", Format::Toml),
            (b"key: \"CANARY-Zq81\n", Format::Yaml),
            (b"key: [CANARY-Zq81\n", Format::Yaml),
            (b"a: CANARY-Zq81\na: CANARY-Zq81\n", Format::Yaml),
        ];
        for (doc, format) in cases {
            let e = parse(doc, format).unwrap_err().to_string();
            assert!(!e.contains(canary), "{format:?} error echoes the document: {e}");
            assert!(e.contains("line"), "{format:?} error lacks a position: {e}");
        }
    }

    #[test]
    fn same_config_in_three_formats_has_one_hash() {
        let j = parse(br#"{"b": 1, "a": {"y": true, "x": "s"}, "l": [1, 2.5]}"#, Format::Json).unwrap();
        let y = parse(b"a:\n  x: s\n  y: true\nl: [1, 2.5]\nb: 1\n", Format::Yaml).unwrap();
        let t = parse(b"b = 1\nl = [1, 2.5]\n[a]\ny = true\nx = \"s\"\n", Format::Toml).unwrap();
        assert_eq!(j.canonical, r#"{"a":{"x":"s","y":true},"b":1,"l":[1,2.5]}"#);
        assert_eq!(j.hash, y.hash);
        assert_eq!(j.hash, t.hash);
        assert!(j.hash.starts_with("sha256:"));
    }

    #[test]
    fn duplicate_keys_are_rejected_in_json_and_yaml() {
        let e = parse(br#"{"a": 1, "a": 2}"#, Format::Json).unwrap_err();
        assert!(e.to_string().contains("duplicate key `a`"), "{e}");
        let e = parse(b"a: 1\na: 2\n", Format::Yaml).unwrap_err();
        assert!(e.to_string().to_lowercase().contains("duplicate"), "{e}");
        assert!(parse(b"a = 1\na = 2\n", Format::Toml).is_err());
    }

    #[test]
    fn limits_and_shape() {
        let big = vec![b' '; MAX_DOCUMENT_BYTES + 1];
        assert!(matches!(parse(&big, Format::Json), Err(DocumentError::TooLarge { .. })));
        assert_eq!(parse(b"[1]", Format::Json), Err(DocumentError::NotAnObject));
        let deep = format!("{}1{}", "{\"a\":".repeat(MAX_DEPTH + 1), "}".repeat(MAX_DEPTH + 1));
        assert!(matches!(parse(deep.as_bytes(), Format::Json), Err(DocumentError::TooDeep { .. })));
        assert!(parse(b"a: .nan\n", Format::Yaml).is_err());
        // Scalar YAML keys become strings; a collision after that conversion is still a duplicate.
        assert!(parse(b"1: a\n\"1\": b\n", Format::Yaml).is_err());
    }

    #[test]
    fn format_from_path() {
        assert_eq!(Format::from_path("C.YML"), Some(Format::Yaml));
        assert_eq!(Format::from_path("c.toml"), Some(Format::Toml));
        assert_eq!(Format::from_path("c.ini"), None);
    }

    mod props {
        use super::*;
        use proptest::prelude::*;

        fn leaf() -> impl Strategy<Value = Value> {
            prop_oneof![
                any::<bool>().prop_map(Value::Bool),
                any::<i64>().prop_map(|i| Value::Number(i.into())),
                "[a-z ]{0,8}".prop_map(Value::String),
            ]
        }
        fn tree() -> impl Strategy<Value = Value> {
            leaf().prop_recursive(4, 32, 6, |inner| {
                prop_oneof![
                    prop::collection::vec(inner.clone(), 0..4).prop_map(Value::Array),
                    prop::collection::btree_map("[a-z]{1,5}", inner, 0..5).prop_map(|m| Value::Object(m.into_iter().collect())),
                ]
            })
        }

        proptest! {
            #[test]
            fn hash_is_stable_across_json_and_yaml(m in prop::collection::btree_map("[a-z]{1,5}", tree(), 0..6)) {
                let v = Value::Object(m.into_iter().collect());
                let json = serde_json::to_vec_pretty(&v).unwrap();
                let yaml = noyalib::to_string(&v).unwrap();
                let a = parse(&json, Format::Json).unwrap();
                let b = parse(yaml.as_bytes(), Format::Yaml).unwrap();
                prop_assert_eq!(&a.value, &v);
                prop_assert_eq!(a.hash, b.hash);
            }
        }
    }
}
