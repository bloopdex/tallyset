//! Path-level semantic diff between two documents.

use crate::schema::escape;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    Added,
    Removed,
    Changed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub pointer: String,
    pub kind: ChangeKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<Value>,
}

/// Changes from `a` to `b`, in pointer order. Objects are compared key by key, arrays index by
/// index; a value whose type differs is one `Changed` entry.
pub fn diff(a: &Value, b: &Value) -> Vec<Change> {
    let mut out = Vec::new();
    walk(a, b, String::new(), &mut out);
    out
}

fn walk(a: &Value, b: &Value, ptr: String, out: &mut Vec<Change>) {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            let mut keys: Vec<&String> = x.keys().chain(y.keys()).collect();
            keys.sort();
            keys.dedup();
            for k in keys {
                let p = format!("{ptr}/{}", escape(k));
                match (x.get(k), y.get(k)) {
                    (Some(u), Some(v)) => walk(u, v, p, out),
                    (Some(u), None) => out.push(Change { pointer: p, kind: ChangeKind::Removed, before: Some(u.clone()), after: None }),
                    (None, Some(v)) => out.push(Change { pointer: p, kind: ChangeKind::Added, before: None, after: Some(v.clone()) }),
                    (None, None) => unreachable!(),
                }
            }
        }
        (Value::Array(x), Value::Array(y)) => {
            for i in 0..x.len().max(y.len()) {
                let p = format!("{ptr}/{i}");
                match (x.get(i), y.get(i)) {
                    (Some(u), Some(v)) => walk(u, v, p, out),
                    (Some(u), None) => out.push(Change { pointer: p, kind: ChangeKind::Removed, before: Some(u.clone()), after: None }),
                    (None, Some(v)) => out.push(Change { pointer: p, kind: ChangeKind::Added, before: None, after: Some(v.clone()) }),
                    (None, None) => unreachable!(),
                }
            }
        }
        _ if a == b => {}
        _ => out.push(Change { pointer: ptr, kind: ChangeKind::Changed, before: Some(a.clone()), after: Some(b.clone()) }),
    }
}

/// Hide secret references in a diff (defense in depth): values at or under the given pointers, and
/// any string that is a `secret://` reference wherever it sits, so a schema that marks secrets in a
/// place the pointer walk does not follow (`$ref`, `allOf`, `additionalProperties`) still masks them.
pub fn mask(changes: &mut [Change], pointers: &[String]) {
    let hidden = Value::String("<secret reference>".into());
    for c in changes {
        let marked = pointers.iter().any(|p| c.pointer == *p || c.pointer.starts_with(&format!("{p}/")));
        for v in [&mut c.before, &mut c.after].into_iter().flatten() {
            if marked {
                *v = hidden.clone();
            } else {
                hide_references(v, &hidden);
            }
        }
    }
}

fn hide_references(v: &mut Value, hidden: &Value) {
    match v {
        Value::String(s) if s.starts_with("secret://") => *v = hidden.clone(),
        Value::Array(items) => items.iter_mut().for_each(|i| hide_references(i, hidden)),
        Value::Object(m) => m.values_mut().for_each(|i| hide_references(i, hidden)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn detects_each_kind() {
        let a = json!({"a": 1, "b": {"c": true}, "l": [1, 2], "gone": "x", "t": 1});
        let b = json!({"a": 2, "b": {"c": true}, "l": [1], "new": null, "t": "1"});
        let d = diff(&a, &b);
        let summary: Vec<(&str, ChangeKind)> = d.iter().map(|c| (c.pointer.as_str(), c.kind)).collect();
        assert_eq!(
            summary,
            vec![
                ("/a", ChangeKind::Changed),
                ("/gone", ChangeKind::Removed),
                ("/l/1", ChangeKind::Removed),
                ("/new", ChangeKind::Added),
                ("/t", ChangeKind::Changed),
            ]
        );
        assert!(diff(&a, &a).is_empty());
    }

    #[test]
    fn escapes_and_masks() {
        let mut d = diff(&json!({"a/b": {"p": "secret://env/A"}}), &json!({"a/b": {"p": "secret://env/B"}}));
        assert_eq!(d[0].pointer, "/a~1b/p");
        mask(&mut d, &["/a~1b".to_string()]);
        assert_eq!(d[0].after, Some(json!("<secret reference>")));
        // Unmarked, but a reference all the same; other values stay visible.
        let mut d = diff(&json!({"x": {"k": 1}}), &json!({"x": {"k": 2, "db": ["secret://vault/db"]}}));
        mask(&mut d, &[]);
        assert_eq!(d[0].after, Some(json!(["<secret reference>"])));
        let mut d = diff(&json!({"x": 1}), &json!({"x": 2}));
        mask(&mut d, &[]);
        assert_eq!(d[0].after, Some(json!(2)));
    }
}
