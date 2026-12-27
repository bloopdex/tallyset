//! docs/api/openapi.yaml and the router agree: every documented operation exists, and every route
//! handler is documented.

mod common;

use common::Server;
use serde_json::{Value, json};
use std::path::Path;
use tallyset_core::document::{Format, parse};

fn spec() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/api/openapi.yaml");
    parse(&std::fs::read(path).unwrap(), Format::Yaml).expect("openapi.yaml parses strictly").value
}

const METHODS: [&str; 5] = ["get", "post", "put", "patch", "delete"];

#[test]
fn every_documented_operation_is_routed() {
    let s = Server::start();
    s.fixture("development");
    let mut checked = 0;
    for (path, item) in spec()["paths"].as_object().unwrap() {
        // Harmless values: ids that do not exist, so nothing real is revoked or changed.
        let url = path
            .replace("{p}", "p")
            .replace("{a}", "web")
            .replace("{e}", "development")
            .replace("{id}", "999999")
            .replace("{seq}", "999")
            .replace("{n}", "999")
            .replace("{username}", "nobody")
            .replace("{action}", "pause");
        for m in METHODS {
            if item.get(m).is_none() {
                continue;
            }
            let body = if matches!(m, "post" | "put" | "patch") { Some(json!({})) } else { None };
            let r = s.req(&m.to_uppercase(), &url, Some(&s.admin), body);
            assert_ne!(r.status, 405, "{m} {path}: method not routed");
            assert!(!(r.status == 404 && r.text.is_empty()), "{m} {path}: no such route");
            checked += 1;
        }
    }
    assert!(checked >= 40, "only {checked} operations documented");
}

#[test]
fn every_route_handler_is_documented() {
    let documented: usize =
        spec()["paths"].as_object().unwrap().values().map(|item| METHODS.iter().filter(|m| item.get(**m).is_some()).count()).sum();
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut handlers = 0;
    for f in ["api.rs", "dist.rs", "metrics.rs", "retention.rs", "rollout.rs"] {
        let text = std::fs::read_to_string(src.join(f)).unwrap();
        for route in text.split(".route(").skip(1) {
            // The handlers of one `.route(path, get(..).post(..))` call, up to the end of that call.
            let call = route.split("))\n").next().unwrap_or(route);
            let call = call.split(")\n").next().unwrap_or(call);
            handlers += METHODS.iter().map(|m| call.matches(&format!("{m}(")).count()).sum::<usize>();
        }
    }
    assert!(handlers >= 40, "the route scan found only {handlers} handlers; the scan is broken");
    assert_eq!(documented, handlers, "openapi.yaml documents {documented} operations, the router has {handlers} handlers");
}
