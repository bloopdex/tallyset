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
    ///
    /// Array positions are not identities across environments, so a scoped field inside an array
    /// makes the whole array environment-scoped.
    pub fn promote(&self, source: &Value, target: Option<&Value>) -> Promotion {
        let mut document = source.clone();
        let from_source = scope_roots(source, self.environment_pointers(source));
        let mut roots = from_source.clone();
        if let Some(t) = target {
            roots.extend(scope_roots(t, self.environment_pointers(t)));
        }
        roots.sort();
        roots.dedup();
        let mut kept = Vec::new();
        for p in &roots {
            remove_at(&mut document, p);
            // The target's value wherever it has one, even an empty array.
            if let Some(v) = target.and_then(|t| t.pointer(p))
                && set_at(&mut document, p, v.clone())
            {
                kept.push(p.clone());
            }
        }
        let left_out: Vec<String> = from_source.into_iter().filter(|p| !kept.contains(p)).collect();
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

/// Each pointer cut at its first array, sorted and deduplicated: the result has object keys only.
fn scope_roots(doc: &Value, pointers: Vec<String>) -> Vec<String> {
    let mut roots: Vec<String> = pointers
        .iter()
        .map(|p| {
            let mut cur = doc;
            let mut root = String::new();
            for t in tokens(p) {
                let Value::Object(m) = cur else { break };
                let Some(next) = m.get(&t) else { break };
                root = format!("{root}/{}", escape(&t));
                cur = next;
                if cur.is_array() {
                    break;
                }
            }
            root
        })
        .filter(|r| !r.is_empty())
        .collect();
    roots.sort();
    roots.dedup();
    // A root inside another root is covered by it.
    let all = roots.clone();
    roots.retain(|r| !all.iter().any(|o| o != r && r.starts_with(&format!("{o}/"))));
    roots
}

/// Remove the object member at `pointer` (object keys only).
fn remove_at(doc: &mut Value, pointer: &str) {
    let mut t = tokens(pointer);
    let Some(last) = t.pop() else { return };
    let mut cur = doc;
    for k in &t {
        match cur.get_mut(k.as_str()) {
            Some(v) if v.is_object() => cur = v,
            _ => return,
        }
    }
    if let Value::Object(m) = cur {
        m.remove(&last);
    }
}

/// Set the object member at `pointer`, creating missing objects on the way. False when the path
/// crosses something that is not an object.
fn set_at(doc: &mut Value, pointer: &str, value: Value) -> bool {
    let mut t = tokens(pointer);
    let Some(last) = t.pop() else { return false };
    let mut cur = doc;
    for k in &t {
        let Value::Object(m) = cur else { return false };
        cur = m.entry(k.clone()).or_insert_with(|| Value::Object(Map::new()));
    }
    match cur {
        Value::Object(m) => {
            m.insert(last, value);
            true
        }
        _ => false,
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

    #[test]
    fn promotion_treats_arrays_with_scoped_fields_as_scoped() {
        let s = Schema::compile(&json!({
            "type": "object",
            "properties": {
                "hosts": {"type": "array", "items": {"type": "string", "x-tallyset-scope": "environment"}},
                "routes": {"type": "array", "items": {"type": "object", "properties": {
                    "path": {"type": "string"}, "upstream": {"type": "string", "x-tallyset-scope": "environment"}}}},
                "a/b": {"type": "string", "x-tallyset-scope": "environment"},
                "n": {"type": "integer"}
            }
        }))
        .unwrap();
        let hosts = |n: usize, env: &str| (0..n).map(|i| json!(format!("{env}-{i}"))).collect::<Vec<_>>();
        // Eleven staging hosts (index 10 sorts before 2 as text), three in production.
        let staging = json!({"hosts": hosts(11, "s"), "routes": [{"path": "/", "upstream": "s"}], "a/b": "s", "n": 2});
        let production = json!({"hosts": hosts(3, "p"), "routes": [{"path": "/old", "upstream": "p"}, {"path": "/x", "upstream": "q"}], "a/b": "p", "n": 1});
        let p = s.promote(&staging, Some(&production));
        assert_eq!(p.document, json!({"hosts": hosts(3, "p"), "routes": production["routes"], "a/b": "p", "n": 2}));
        assert_eq!(p.kept, vec!["/a~1b", "/hosts", "/routes"]);
        assert!(p.left_out.is_empty());
        // Nothing of staging's scoped arrays reaches an empty environment.
        let p = s.promote(&staging, None);
        assert_eq!(p.document, json!({"n": 2}));
        assert_eq!(p.left_out, vec!["/a~1b", "/hosts", "/routes"]);
        // Production has fewer hosts than staging, or none: still only production's.
        let p = s.promote(&staging, Some(&json!({"hosts": [], "n": 1})));
        assert_eq!(p.document["hosts"], json!([]));
    }
}
