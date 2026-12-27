//! JSON Schema 2020-12 validation with located diagnostics that never echo document values.
//!
//! Tallyset annotations:
//! - `"x-tallyset-secret": true`: the value must be a `secret://<provider>/<path>` reference.
//! - `"x-tallyset-scope": "shared" | "environment"`: environment-scoped fields are never promoted.
//! - `"deprecated": true` (standard): using the field produces a warning.

use jsonschema::error::ValidationErrorKind;
use jsonschema::{Draft, Keyword, ValidationError, Validator, paths::Location};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::fmt;

pub const SECRET_KEYWORD: &str = "x-tallyset-secret";
pub const SCOPE_KEYWORD: &str = "x-tallyset-scope";
const DRAFT_2020_12: &str = "https://json-schema.org/draft/2020-12/schema";

/// One located finding: an RFC 6901 pointer into the document, the schema keyword, a message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Violation {
    pub pointer: String,
    pub keyword: String,
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    pub violations: Vec<Violation>,
    pub warnings: Vec<Violation>,
}

impl Report {
    pub fn is_valid(&self) -> bool {
        self.violations.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaError(pub String);

impl fmt::Display for SchemaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid schema: {}", self.0)
    }
}

impl std::error::Error for SchemaError {}

/// A compiled schema. Remote and file `$ref`s are never fetched (the resolvers are compiled out).
pub struct Schema {
    raw: Value,
    validator: Validator,
}

impl fmt::Debug for Schema {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Schema").finish_non_exhaustive()
    }
}

/// True if `s` is a well-formed secret reference.
pub fn is_secret_reference(s: &str) -> bool {
    let Some(rest) = s.strip_prefix("secret://") else { return false };
    let Some((provider, path)) = rest.split_once('/') else { return false };
    let provider_ok = !provider.is_empty()
        && provider.len() <= 32
        && provider.starts_with(|c: char| c.is_ascii_lowercase())
        && provider.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    provider_ok && !path.is_empty() && !path.chars().any(|c| c.is_whitespace() || c.is_control())
}

struct SecretRef;

impl<'i> Keyword<'i> for SecretRef {
    fn validate(&self, instance: &'i Value) -> Result<(), ValidationError<'i>> {
        if self.is_valid(instance) {
            Ok(())
        } else {
            Err(ValidationError::custom("must be a secret reference `secret://<provider>/<path>`; literal values are not accepted"))
        }
    }
    fn is_valid(&self, instance: &'i Value) -> bool {
        instance.as_str().is_some_and(is_secret_reference)
    }
}

struct NoOp;

impl<'i> Keyword<'i> for NoOp {
    fn validate(&self, _: &'i Value) -> Result<(), ValidationError<'i>> {
        Ok(())
    }
    fn is_valid(&self, _: &'i Value) -> bool {
        true
    }
}

impl Schema {
    pub fn compile(raw: &Value) -> Result<Schema, SchemaError> {
        let obj = raw.as_object().ok_or_else(|| SchemaError("a schema must be a JSON object".into()))?;
        if let Some(d) = obj.get("$schema")
            && d.as_str().map(|s| s.trim_end_matches('#')) != Some(DRAFT_2020_12)
        {
            return Err(SchemaError(format!("only JSON Schema 2020-12 is supported (`$schema`: {DRAFT_2020_12})")));
        }
        let validator = jsonschema::options()
            .with_draft(Draft::Draft202012)
            .should_validate_formats(true)
            .with_keyword(SECRET_KEYWORD, |_: &Map<String, Value>, v: &Value, _: Location| {
                if v.as_bool() == Some(true) {
                    Ok(Box::new(SecretRef) as Box<dyn for<'i> Keyword<'i>>)
                } else {
                    Err(ValidationError::schema(format!("`{SECRET_KEYWORD}` must be `true` when present")))
                }
            })
            .with_keyword(SCOPE_KEYWORD, |_: &Map<String, Value>, v: &Value, _: Location| match v.as_str() {
                Some("shared" | "environment") => Ok(Box::new(NoOp) as Box<dyn for<'i> Keyword<'i>>),
                _ => Err(ValidationError::schema(format!("`{SCOPE_KEYWORD}` must be \"shared\" or \"environment\""))),
            })
            .build(raw)
            .map_err(|e| SchemaError(e.to_string()))?;
        Ok(Schema { raw: raw.clone(), validator })
    }

    pub fn raw(&self) -> &Value {
        &self.raw
    }

    pub fn validate(&self, doc: &Value) -> Report {
        let mut violations: Vec<Violation> = self
            .validator
            .iter_errors(doc)
            .map(|e| {
                let keyword = keyword_of(e.kind(), &e.schema_path().to_string());
                let message = message_of(e.kind(), &self.raw, &e.schema_path().to_string());
                Violation { pointer: e.instance_path().to_string(), keyword, message }
            })
            .collect();
        violations.sort_by(|a, b| (&a.pointer, &a.keyword).cmp(&(&b.pointer, &b.keyword)));
        violations.dedup();
        let warnings = marks(&self.raw, doc)
            .into_iter()
            .filter(|(_, m)| *m == Mark::Deprecated)
            .map(|(pointer, _)| Violation { pointer, keyword: "deprecated".into(), message: "this field is deprecated".into() })
            .collect();
        Report { violations, warnings }
    }

    /// Pointers of present values the schema marks as secret references.
    pub fn secret_pointers(&self, doc: &Value) -> Vec<String> {
        pointers_with(&self.raw, doc, Mark::Secret)
    }

    /// Pointers of present values the schema scopes to one environment.
    pub fn environment_pointers(&self, doc: &Value) -> Vec<String> {
        pointers_with(&self.raw, doc, Mark::Environment)
    }

    /// The document `source` becomes when promoted into an environment whose current document is
    /// `target`: everything from `source`, except fields scoped to one environment, which keep the
    /// target's values (or are left out when the target has none).
    pub fn promote(&self, source: &Value, target: Option<&Value>) -> Promotion {
        let mut document = source.clone();
        let mut from_source = self.environment_pointers(source);
        // Deepest and highest-indexed first, so removing one does not move another.
        from_source.sort_by(|a, b| b.cmp(a));
        for p in &from_source {
            remove_at(&mut document, p);
        }
        let kept = target.map(|t| self.environment_pointers(t)).unwrap_or_default();
        for p in &kept {
            if let Some(v) = target.and_then(|t| t.pointer(p)) {
                set_at(&mut document, p, v.clone());
            }
        }
        let mut left_out: Vec<String> = from_source.into_iter().filter(|p| !kept.contains(p)).collect();
        left_out.sort();
        Promotion { document, kept, left_out }
    }
}

/// The result of [`Schema::promote`].
#[derive(Debug, Clone, PartialEq)]
pub struct Promotion {
    pub document: Value,
    /// Environment-scoped fields that keep the target environment's values.
    pub kept: Vec<String>,
    /// Environment-scoped fields of the source that the target does not have; they are left out.
    pub left_out: Vec<String>,
}

fn tokens(pointer: &str) -> Vec<String> {
    pointer.split('/').skip(1).map(|t| t.replace("~1", "/").replace("~0", "~")).collect()
}

fn remove_at(doc: &mut Value, pointer: &str) {
    let mut t = tokens(pointer);
    let Some(last) = t.pop() else { return };
    let mut cur = doc;
    for k in &t {
        cur = match cur {
            Value::Object(m) => match m.get_mut(k) {
                Some(v) => v,
                None => return,
            },
            Value::Array(a) => match k.parse::<usize>().ok().and_then(|i| a.get_mut(i)) {
                Some(v) => v,
                None => return,
            },
            _ => return,
        };
    }
    match cur {
        Value::Object(m) => _ = m.remove(&last),
        Value::Array(a) => {
            if let Some(i) = last.parse::<usize>().ok().filter(|i| *i < a.len()) {
                a.remove(i);
            }
        }
        _ => {}
    }
}

/// Set the value at `pointer`, creating missing objects on the way; array positions must exist.
fn set_at(doc: &mut Value, pointer: &str, value: Value) {
    let mut t = tokens(pointer);
    let Some(last) = t.pop() else { return };
    let mut cur = doc;
    for k in &t {
        cur = match cur {
            Value::Object(m) => m.entry(k.clone()).or_insert_with(|| Value::Object(Map::new())),
            Value::Array(a) => match k.parse::<usize>().ok().and_then(|i| a.get_mut(i)) {
                Some(v) => v,
                None => return,
            },
            _ => return,
        };
    }
    match cur {
        Value::Object(m) => _ = m.insert(last, value),
        Value::Array(a) => {
            if let Some(slot) = last.parse::<usize>().ok().and_then(|i| a.get_mut(i)) {
                *slot = value;
            }
        }
        _ => {}
    }
}

fn pointers_with(schema: &Value, doc: &Value, mark: Mark) -> Vec<String> {
    marks(schema, doc).into_iter().filter(|(_, m)| *m == mark).map(|(p, _)| p).collect()
}

fn keyword_of(kind: &ValidationErrorKind, schema_path: &str) -> String {
    match kind {
        ValidationErrorKind::Custom { keyword, .. } => keyword.clone(),
        _ => schema_path.rsplit('/').next().unwrap_or_default().to_string(),
    }
}

/// A message built from the schema side only: the document's values never appear.
fn message_of(kind: &ValidationErrorKind, schema: &Value, schema_path: &str) -> String {
    match kind {
        ValidationErrorKind::Required { property } => format!("missing required field {property}"),
        ValidationErrorKind::AdditionalProperties { unexpected } => {
            format!("unexpected field(s): {}", unexpected.join(", "))
        }
        ValidationErrorKind::Custom { message, .. } => message.clone(),
        ValidationErrorKind::FalseSchema => "no value is allowed here".into(),
        _ => {
            let keyword = schema_path.rsplit('/').next().unwrap_or_default();
            match schema.pointer(schema_path) {
                Some(expected) => {
                    let mut e = expected.to_string();
                    if e.len() > 200 {
                        e.truncate(197);
                        e.push_str("...");
                    }
                    format!("does not satisfy `{keyword}`: {e}")
                }
                None => format!("does not satisfy `{keyword}`"),
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mark {
    Deprecated,
    Secret,
    Environment,
}

/// Walk `properties` and `items` of the schema alongside the document, collecting marked pointers
/// for values that are present. `$ref`, `allOf` and other combinators are not followed.
fn marks(schema: &Value, doc: &Value) -> Vec<(String, Mark)> {
    let mut out = Vec::new();
    walk(schema, doc, String::new(), &mut out);
    out
}

fn walk(schema: &Value, doc: &Value, ptr: String, out: &mut Vec<(String, Mark)>) {
    let Some(s) = schema.as_object() else { return };
    if !ptr.is_empty() {
        if s.get("deprecated") == Some(&Value::Bool(true)) {
            out.push((ptr.clone(), Mark::Deprecated));
        }
        if s.get(SECRET_KEYWORD) == Some(&Value::Bool(true)) {
            out.push((ptr.clone(), Mark::Secret));
        }
        if s.get(SCOPE_KEYWORD).and_then(Value::as_str) == Some("environment") {
            out.push((ptr.clone(), Mark::Environment));
        }
    }
    match doc {
        Value::Object(fields) => {
            if let Some(Value::Object(props)) = s.get("properties") {
                for (k, sub) in props {
                    if let Some(v) = fields.get(k) {
                        walk(sub, v, format!("{ptr}/{}", escape(k)), out);
                    }
                }
            }
        }
        Value::Array(items) => {
            if let Some(sub) = s.get("items") {
                for (i, v) in items.iter().enumerate() {
                    walk(sub, v, format!("{ptr}/{i}"), out);
                }
            }
        }
        _ => {}
    }
}

/// RFC 6901 escaping of one reference token.
pub fn escape(token: &str) -> String {
    token.replace('~', "~0").replace('/', "~1")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn schema() -> Schema {
        Schema::compile(&json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["port", "db"],
            "properties": {
                "port": {"type": "integer", "minimum": 1, "maximum": 65535},
                "mode": {"enum": ["fast", "safe"]},
                "old": {"type": "string", "deprecated": true},
                "db": {
                    "type": "object",
                    "properties": {
                        "password": {"type": "string", "x-tallyset-secret": true},
                        "host": {"type": "string", "x-tallyset-scope": "environment"}
                    }
                }
            }
        }))
        .unwrap()
    }

    #[test]
    fn valid_document_with_warning() {
        let r = schema().validate(&json!({"port": 8080, "old": "x", "db": {"password": "secret://env/DB_PASS"}}));
        assert!(r.is_valid(), "{r:?}");
        assert_eq!(r.warnings.len(), 1);
        assert_eq!(r.warnings[0].pointer, "/old");
    }

    #[test]
    fn violations_are_located_and_never_echo_values() {
        let doc = json!({"port": 70000, "mode": "turbo-hunter2", "extra": 1,
                         "db": {"password": "hunter2-literal"}});
        let r = schema().validate(&doc);
        let text = serde_json::to_string(&r).unwrap();
        assert!(!text.contains("hunter2"), "value leaked: {text}");
        assert!(!text.contains("70000"), "value leaked: {text}");
        let at = |p: &str| r.violations.iter().find(|v| v.pointer == p).unwrap_or_else(|| panic!("no violation at {p}: {r:?}"));
        assert_eq!(at("/port").keyword, "maximum");
        assert!(at("/port").message.contains("65535"));
        assert_eq!(at("/mode").keyword, "enum");
        assert_eq!(at("/db/password").keyword, SECRET_KEYWORD);
        assert!(at("").message.contains("extra"));
    }

    #[test]
    fn missing_required_is_reported() {
        let r = schema().validate(&json!({"port": 1}));
        assert_eq!(r.violations.len(), 1);
        assert_eq!(r.violations[0].keyword, "required");
        assert!(r.violations[0].message.contains("db"));
    }

    #[test]
    fn secret_reference_syntax() {
        assert!(is_secret_reference("secret://env/DB_PASS"));
        assert!(is_secret_reference("secret://secretflow/payments/db"));
        assert!(!is_secret_reference("secret://Env/x"));
        assert!(!is_secret_reference("secret://env/"));
        assert!(!is_secret_reference("secret://env/a b"));
        assert!(!is_secret_reference("vault:x"));
    }

    #[test]
    fn schema_errors() {
        assert!(Schema::compile(&json!(true)).is_err());
        assert!(Schema::compile(&json!({"$schema": "http://json-schema.org/draft-07/schema#"})).is_err());
        assert!(Schema::compile(&json!({"$schema": DRAFT_2020_12})).is_ok());
        assert!(Schema::compile(&json!({"properties": {"a": {"x-tallyset-secret": false}}})).is_err());
        assert!(Schema::compile(&json!({"properties": {"a": {"x-tallyset-scope": "global"}}})).is_err());
        // Remote references are never fetched.
        assert!(Schema::compile(&json!({"$ref": "https://example.com/s.json"})).is_err());
    }

    #[test]
    fn pointers() {
        let s = schema();
        let doc = json!({"port": 1, "db": {"password": "secret://env/P", "host": "h"}});
        assert_eq!(s.secret_pointers(&doc), vec!["/db/password"]);
        assert_eq!(s.environment_pointers(&doc), vec!["/db/host"]);
    }

    #[test]
    fn promotion_keeps_the_target_environment_values() {
        let s = Schema::compile(&json!({
            "type": "object",
            "properties": {
                "timeout": {"type": "integer"},
                "url": {"type": "string", "x-tallyset-scope": "environment"},
                "db": {"type": "object", "properties": {"host": {"type": "string", "x-tallyset-scope": "environment"}, "pool": {"type": "integer"}}},
                "region": {"type": "string", "x-tallyset-scope": "environment"}
            }
        }))
        .unwrap();
        let staging = json!({"timeout": 900, "url": "https://staging", "db": {"host": "db.staging", "pool": 20}, "region": "eu"});
        let production = json!({"timeout": 500, "url": "https://prod", "db": {"host": "db.prod", "pool": 10}});
        let p = s.promote(&staging, Some(&production));
        assert_eq!(p.document, json!({"timeout": 900, "url": "https://prod", "db": {"host": "db.prod", "pool": 20}}));
        assert_eq!(p.kept, vec!["/db/host", "/url"]);
        assert_eq!(p.left_out, vec!["/region"]);
        // Into an empty environment: scoped fields are left out, everything else is carried.
        let p = s.promote(&staging, None);
        assert_eq!(p.document, json!({"timeout": 900, "db": {"pool": 20}}));
        assert_eq!(p.left_out, vec!["/db/host", "/region", "/url"]);
    }
}
