//! Any bytes, in any of the three formats: parsing never crashes, and what parses has one
//! canonical form that parses back to the same value and hash.
#![no_main]

use libfuzzer_sys::fuzz_target;
use tallyset_core::document::{Format, parse};

fuzz_target!(|data: &[u8]| {
    let Some((&f, rest)) = data.split_first() else { return };
    let format = [Format::Json, Format::Yaml, Format::Toml][usize::from(f % 3)];
    if let Ok(d) = parse(rest, format) {
        let again = parse(d.canonical.as_bytes(), Format::Json).expect("canonical JSON parses");
        assert_eq!(again.hash, d.hash);
        assert_eq!(again.value, d.value);
    }
});
