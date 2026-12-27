//! Explanatory schema compatibility (ADR-002 §3): what changes between two schema versions, and
//! whether documents that were valid under the old one stay valid under the new one.
//!
//! - **Breaking**: some document valid under the old schema may be refused by the new one.
//! - **Compatible**: every document valid under the old schema stays valid.
//! - **Review**: the profile cannot decide (a keyword outside it changed, or a pattern or format
//!   changed). Never passes silently.
//!
//! The exact check, a concrete document against the schemas consumers declared, is validation
//! itself; this module explains schema-to-schema changes.

use crate::schema::{SCOPE_KEYWORD, SECRET_KEYWORD, escape};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    Compatible,
    Review,
    Breaking,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchemaChange {
    /// Pointer into the schema, e.g. `/properties/db/properties/port/maximum`.
    pub pointer: String,
    pub verdict: Verdict,
    pub message: String,
}

/// The overall verdict: the worst of the changes, `Compatible` when there are none.
pub fn verdict(changes: &[SchemaChange]) -> Verdict {
    changes.iter().map(|c| c.verdict).max().unwrap_or(Verdict::Compatible)
}

/// Keywords that do not affect which documents are valid.
const ANNOTATIONS: &[&str] = &["title", "description", "examples", "$comment", "default", "deprecated", SCOPE_KEYWORD];
/// Keywords this module reasons about.
const PROFILE: &[&str] = &[
    "type",
    "properties",
    "required",
    "additionalProperties",
    "items",
    "enum",
    "const",
    "oneOf",
    "minimum",
    "maximum",
    "exclusiveMinimum",
    "exclusiveMaximum",
    "minLength",
    "maxLength",
    "pattern",
    "format",
    SECRET_KEYWORD,
];

pub fn compare(old: &Value, new: &Value) -> Vec<SchemaChange> {
    let mut out = Vec::new();
    node(&normalize(old), &normalize(new), "", &mut out);
    out
}

/// `true` and an absent schema accept anything; `false` accepts nothing.
fn normalize(v: &Value) -> Map<String, Value> {
    match v {
        Value::Object(m) => m.clone(),
        Value::Bool(false) => Map::from_iter([("not".to_owned(), Value::Object(Map::new()))]),
        _ => Map::new(),
    }
}

fn push(out: &mut Vec<SchemaChange>, pointer: String, verdict: Verdict, message: impl Into<String>) {
    out.push(SchemaChange { pointer, verdict, message: message.into() });
}

fn node(o: &Map<String, Value>, n: &Map<String, Value>, ptr: &str, out: &mut Vec<SchemaChange>) {
    use Verdict::*;
    let at = |k: &str| format!("{ptr}/{}", escape(k));

    types(o.get("type"), n.get("type"), at("type"), out);
    properties(o, n, ptr, out);

    let req = |m: &Map<String, Value>| -> BTreeSet<String> {
        m.get("required")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
            .unwrap_or_default()
    };
    let (ro, rn) = (req(o), req(n));
    for k in rn.difference(&ro) {
        push(out, at("required"), Breaking, format!("`{k}` is now required"));
    }
    for k in ro.difference(&rn) {
        push(out, at("required"), Compatible, format!("`{k}` is no longer required"));
    }

    match (o.get("additionalProperties"), n.get("additionalProperties")) {
        (a, b) if a == b => {}
        (_, Some(Value::Bool(false))) => push(out, at("additionalProperties"), Breaking, "fields not in the schema are now refused"),
        (Some(Value::Bool(false)), _) => push(out, at("additionalProperties"), Compatible, "fields not in the schema are now allowed"),
        (a, b) => {
            node(&normalize(a.unwrap_or(&Value::Bool(true))), &normalize(b.unwrap_or(&Value::Bool(true))), &at("additionalProperties"), out)
        }
    }
    if o.get("items") != n.get("items") {
        node(
            &normalize(o.get("items").unwrap_or(&Value::Bool(true))),
            &normalize(n.get("items").unwrap_or(&Value::Bool(true))),
            &at("items"),
            out,
        );
    }

    values(o, n, ptr, out);
    bounds(o, n, ptr, out);

    for k in ["pattern", "format"] {
        match (o.get(k), n.get(k)) {
            (a, b) if a == b => {}
            (_, None) => push(out, at(k), Compatible, format!("`{k}` removed")),
            (None, Some(_)) => push(out, at(k), Breaking, format!("`{k}` added")),
            _ => push(out, at(k), Review, format!("`{k}` changed: check existing values by hand")),
        }
    }
    let secret = |m: &Map<String, Value>| m.get(SECRET_KEYWORD) == Some(&Value::Bool(true));
    match (secret(o), secret(n)) {
        (false, true) => push(out, at(SECRET_KEYWORD), Breaking, "now a secret: literal values are refused, use a `secret://` reference"),
        (true, false) => push(out, at(SECRET_KEYWORD), Compatible, "no longer a secret"),
        _ => {}
    }
    if o.get(SCOPE_KEYWORD) != n.get(SCOPE_KEYWORD) {
        push(out, at(SCOPE_KEYWORD), Compatible, "promotion scope changed");
    }
    if o.get("default") != n.get("default") {
        push(out, at("default"), Compatible, "default changed");
    }

    let keys: BTreeSet<&String> = o.keys().chain(n.keys()).collect();
    for k in keys {
        if !PROFILE.contains(&k.as_str()) && !ANNOTATIONS.contains(&k.as_str()) && o.get(k) != n.get(k) {
            push(out, at(k), Review, format!("`{k}` changed; it is outside the analysed profile"));
        }
    }
}

fn type_set(v: Option<&Value>) -> Option<BTreeSet<String>> {
    match v? {
        Value::String(s) => Some(BTreeSet::from([s.clone()])),
        Value::Array(a) => Some(a.iter().filter_map(|t| t.as_str().map(str::to_owned)).collect()),
        _ => None,
    }
}

fn types(o: Option<&Value>, n: Option<&Value>, ptr: String, out: &mut Vec<SchemaChange>) {
    let (o, n) = (type_set(o), type_set(n));
    match (o, n) {
        (a, b) if a == b => {}
        (_, None) => push(out, ptr, Verdict::Compatible, "type no longer restricted"),
        (None, Some(n)) => push(out, ptr, Verdict::Breaking, format!("type now restricted to {}", list(&n))),
        (Some(o), Some(n)) => {
            let covered = |t: &String| n.contains(t) || (t == "integer" && n.contains("number"));
            let lost: BTreeSet<String> = o.iter().filter(|t| !covered(t)).cloned().collect();
            if !lost.is_empty() {
                push(out, ptr.clone(), Verdict::Breaking, format!("type {} no longer accepted", list(&lost)));
            }
            if n.iter().any(|t| !o.contains(t)) {
                push(out, ptr, Verdict::Compatible, format!("type widened to {}", list(&n)));
            }
        }
    }
}

fn list(s: &BTreeSet<String>) -> String {
    s.iter().map(|t| format!("`{t}`")).collect::<Vec<_>>().join(", ")
}

fn properties(o: &Map<String, Value>, n: &Map<String, Value>, ptr: &str, out: &mut Vec<SchemaChange>) {
    let empty = Map::new();
    let po = o.get("properties").and_then(Value::as_object).unwrap_or(&empty);
    let pn = n.get("properties").and_then(Value::as_object).unwrap_or(&empty);
    let closed = |m: &Map<String, Value>| m.get("additionalProperties") == Some(&Value::Bool(false));
    for (k, so) in po {
        let p = format!("{ptr}/properties/{}", escape(k));
        match pn.get(k) {
            Some(sn) => {
                if so != sn {
                    node(&normalize(so), &normalize(sn), &p, out);
                }
            }
            None if closed(n) => push(out, p, Verdict::Breaking, format!("`{k}` removed: documents that set it are refused")),
            None if n.get("additionalProperties").is_some_and(|a| a != &Value::Bool(true)) => {
                push(out, p, Verdict::Review, format!("`{k}` removed: it now falls under `additionalProperties`"))
            }
            None => push(out, p, Verdict::Compatible, format!("`{k}` removed from the schema (now unconstrained)")),
        }
    }
    for (k, sn) in pn {
        if po.contains_key(k) {
            continue;
        }
        let p = format!("{ptr}/properties/{}", escape(k));
        if closed(o) {
            push(out, p, Verdict::Compatible, format!("`{k}` added"));
        } else if sn != &Value::Bool(true) && sn.as_object().is_none_or(|m| !m.is_empty()) {
            push(
                out,
                p,
                Verdict::Review,
                format!("`{k}` added where other fields were allowed: existing documents may use it differently"),
            );
        } else {
            push(out, p, Verdict::Compatible, format!("`{k}` added"));
        }
    }
}

/// `enum`, `const` and `oneOf` of `const`: the set of allowed values.
fn allowed(m: &Map<String, Value>) -> Result<Option<Vec<Value>>, ()> {
    let mut sets: Vec<Vec<Value>> = Vec::new();
    if let Some(Value::Array(e)) = m.get("enum") {
        sets.push(e.clone());
    }
    if let Some(c) = m.get("const") {
        sets.push(vec![c.clone()]);
    }
    if let Some(Value::Array(one)) = m.get("oneOf") {
        let consts: Option<Vec<Value>> =
            one.iter().map(|s| s.as_object().filter(|s| s.len() <= 3).and_then(|s| s.get("const").cloned())).collect();
        sets.push(consts.ok_or(())?);
    }
    Ok(sets.into_iter().reduce(|a, b| a.into_iter().filter(|v| b.contains(v)).collect()))
}

fn values(o: &Map<String, Value>, n: &Map<String, Value>, ptr: &str, out: &mut Vec<SchemaChange>) {
    let same = ["enum", "const", "oneOf"].iter().all(|k| o.get(*k) == n.get(*k));
    if same {
        return;
    }
    let p = format!("{ptr}/enum");
    match (allowed(o), allowed(n)) {
        (Ok(a), Ok(b)) => match (a, b) {
            (_, None) => push(out, p, Verdict::Compatible, "allowed values no longer restricted"),
            (None, Some(_)) => push(out, p, Verdict::Breaking, "values now restricted to a fixed set"),
            (Some(a), Some(b)) => {
                let removed = a.iter().filter(|v| !b.contains(v)).count();
                let added = b.iter().filter(|v| !a.contains(v)).count();
                if removed > 0 {
                    push(out, p.clone(), Verdict::Breaking, format!("{removed} allowed value(s) removed"));
                }
                if added > 0 {
                    push(out, p, Verdict::Compatible, format!("{added} allowed value(s) added"));
                }
            }
        },
        _ => push(out, format!("{ptr}/oneOf"), Verdict::Review, "`oneOf` changed and is not a list of constants"),
    }
}

fn bounds(o: &Map<String, Value>, n: &Map<String, Value>, ptr: &str, out: &mut Vec<SchemaChange>) {
    // (keyword, true when a larger value is stricter)
    for (k, larger_is_stricter) in [
        ("minimum", true),
        ("exclusiveMinimum", true),
        ("minLength", true),
        ("maximum", false),
        ("exclusiveMaximum", false),
        ("maxLength", false),
    ] {
        let p = format!("{ptr}/{k}");
        match (o.get(k).and_then(Value::as_f64), n.get(k).and_then(Value::as_f64)) {
            (a, b) if a == b => {}
            (_, None) => push(out, p, Verdict::Compatible, format!("`{k}` removed")),
            (None, Some(b)) => push(out, p, Verdict::Breaking, format!("`{k}` {b} added")),
            (Some(a), Some(b)) => {
                let stricter = if larger_is_stricter { b > a } else { b < a };
                let (verdict, word) = if stricter { (Verdict::Breaking, "tightened") } else { (Verdict::Compatible, "relaxed") };
                push(out, p, verdict, format!("`{k}` {word} from {a} to {b}"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn base() -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["port"],
            "properties": {
                "port": {"type": "integer", "minimum": 1, "maximum": 65535},
                "mode": {"enum": ["fast", "safe"]},
                "name": {"type": "string", "maxLength": 20},
                "key": {"type": "string", "x-tallyset-secret": true}
            }
        })
    }

    fn with(f: impl FnOnce(&mut Value)) -> Vec<SchemaChange> {
        let mut n = base();
        f(&mut n);
        compare(&base(), &n)
    }

    fn one(changes: &[SchemaChange]) -> (&str, Verdict) {
        assert_eq!(changes.len(), 1, "{changes:#?}");
        (changes[0].pointer.as_str(), changes[0].verdict)
    }

    #[test]
    fn identical_and_annotation_only_changes_are_compatible() {
        assert!(compare(&base(), &base()).is_empty());
        let c = with(|s| s["properties"]["port"]["description"] = json!("listening port"));
        assert!(c.is_empty(), "{c:?}");
        let c = with(|s| s["properties"]["port"]["default"] = json!(8080));
        assert_eq!(verdict(&c), Verdict::Compatible);
    }

    #[test]
    fn classifies_each_profile_rule() {
        use Verdict::*;
        let cases: Vec<(Box<dyn Fn(&mut Value)>, &str, Verdict)> = vec![
            (Box::new(|s| s["required"] = json!(["port", "mode"])), "/required", Breaking),
            (Box::new(|s| s["required"] = json!([])), "/required", Compatible),
            (Box::new(|s| s["properties"]["extra"] = json!({"type": "string"})), "/properties/extra", Compatible),
            (Box::new(|s| _ = s["properties"].as_object_mut().unwrap().remove("name")), "/properties/name", Breaking),
            (Box::new(|s| s["properties"]["port"]["type"] = json!("string")), "/properties/port/type", Breaking),
            (Box::new(|s| s["properties"]["port"]["type"] = json!("number")), "/properties/port/type", Compatible),
            (Box::new(|s| s["properties"]["port"]["maximum"] = json!(1024)), "/properties/port/maximum", Breaking),
            (Box::new(|s| s["properties"]["port"]["minimum"] = json!(0)), "/properties/port/minimum", Compatible),
            (Box::new(|s| s["properties"]["name"]["maxLength"] = json!(10)), "/properties/name/maxLength", Breaking),
            (Box::new(|s| s["properties"]["mode"]["enum"] = json!(["fast"])), "/properties/mode/enum", Breaking),
            (Box::new(|s| s["properties"]["mode"]["enum"] = json!(["fast", "safe", "eco"])), "/properties/mode/enum", Compatible),
            (Box::new(|s| s["properties"]["name"]["pattern"] = json!("^[a-z]+$")), "/properties/name/pattern", Breaking),
            (Box::new(|s| s["properties"]["name"]["x-tallyset-secret"] = json!(true)), "/properties/name/x-tallyset-secret", Breaking),
            (Box::new(|s| s["properties"]["key"]["x-tallyset-secret"] = json!(false)), "/properties/key/x-tallyset-secret", Compatible),
            (Box::new(|s| s["additionalProperties"] = json!(true)), "/additionalProperties", Compatible),
            (Box::new(|s| s["properties"]["name"]["minItems"] = json!(1)), "/properties/name/minItems", Review),
            (Box::new(|s| s["properties"]["port"]["multipleOf"] = json!(2)), "/properties/port/multipleOf", Review),
        ];
        for (change, pointer, want) in cases {
            let c = with(change);
            assert!(!c.is_empty() && c.iter().all(|x| x.pointer == pointer), "{c:#?}");
            assert_eq!(verdict(&c), want, "{c:#?}");
        }
    }

    #[test]
    fn changed_patterns_need_review_and_open_objects_are_careful() {
        let mut old = base();
        old["properties"]["name"]["pattern"] = json!("^[a-z]+$");
        let mut new = old.clone();
        new["properties"]["name"]["pattern"] = json!("^[a-z0-9]+$");
        assert_eq!(one(&compare(&old, &new)), ("/properties/name/pattern", Verdict::Review));

        let open = json!({"type": "object", "properties": {"a": {"type": "string"}}});
        let added = json!({"type": "object", "properties": {"a": {"type": "string"}, "b": {"type": "integer"}}});
        assert_eq!(one(&compare(&open, &added)), ("/properties/b", Verdict::Review));
        let closed = json!({"type": "object", "properties": {"a": {"type": "string"}}, "additionalProperties": false});
        assert_eq!(verdict(&compare(&open, &closed)), Verdict::Breaking);
    }

    #[test]
    fn nested_items_and_one_of_constants() {
        let old = json!({"type": "array", "items": {"type": "object", "properties": {"x": {"oneOf": [{"const": 1}, {"const": 2}]}}}});
        let new = json!({"type": "array", "items": {"type": "object", "properties": {"x": {"oneOf": [{"const": 1}]}}}});
        assert_eq!(one(&compare(&old, &new)), ("/items/properties/x/enum", Verdict::Breaking));
        assert_eq!(verdict(&compare(&new, &old)), Verdict::Compatible);
        assert_eq!(verdict(&compare(&json!(true), &json!(false))), Verdict::Review);
    }
}
