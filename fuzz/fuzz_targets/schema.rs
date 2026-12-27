//! A schema and a document (JSON, separated by the first NUL byte): compiling, validating,
//! promoting and comparing never crash, and a schema compared with itself has no changes.
#![no_main]

use libfuzzer_sys::fuzz_target;
use serde_json::Value;
use tallyset_core::compat::compare;
use tallyset_core::schema::Schema;

fuzz_target!(|data: &[u8]| {
    let mut parts = data.splitn(2, |&b| b == 0);
    let (Some(a), Some(b)) = (parts.next(), parts.next()) else { return };
    let (Ok(raw), Ok(doc)) = (serde_json::from_slice::<Value>(a), serde_json::from_slice::<Value>(b)) else { return };
    assert!(compare(&raw, &raw).is_empty());
    let _ = compare(&raw, &doc);
    if let Ok(s) = Schema::compile(&raw) {
        let _ = s.validate(&doc);
        let _ = s.secret_pointers(&doc);
        let _ = s.environment_pointers(&doc);
        let _ = s.promote(&doc, Some(&doc));
    }
});
