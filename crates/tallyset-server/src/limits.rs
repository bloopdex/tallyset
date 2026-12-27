//! Fixed-window rate limiting, in memory.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The rate-limit key for a client address. An IPv6 client is its /64: one host is usually given a whole
/// /64, so counting single addresses would let it pick a new one per request.
pub fn client_key(ip: IpAddr) -> String {
    match ip.to_canonical() {
        IpAddr::V6(v6) => {
            let s = v6.segments();
            format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
        }
        v4 => v4.to_string(),
    }
}

#[derive(Default)]
pub struct Limiter {
    /// key → (window start, window length, count)
    windows: Mutex<HashMap<String, (Instant, Duration, u32)>>,
}

impl Limiter {
    /// Count one event for `key`; false once `limit` events happened within the current `window`.
    pub fn allow(&self, key: &str, limit: u32, window: Duration) -> bool {
        let now = Instant::now();
        let mut map = self.windows.lock().expect("limiter mutex");
        if map.len() > 100_000 {
            // Each entry expires by its own window, so a flood of short-window keys cannot cut a long lockout short.
            map.retain(|_, (start, w, _)| now.duration_since(*start) < *w);
        }
        let entry = map.entry(key.to_owned()).or_insert((now, window, 0));
        if now.duration_since(entry.0) >= window {
            *entry = (now, window, 0);
        }
        entry.2 += 1;
        entry.2 <= limit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_within_a_window_and_resets() {
        let l = Limiter::default();
        let w = Duration::from_millis(50);
        assert!((0..3).all(|_| l.allow("k", 3, w)));
        assert!(!l.allow("k", 3, w));
        assert!(l.allow("other", 3, w));
        std::thread::sleep(Duration::from_millis(60));
        assert!(l.allow("k", 3, w));
    }

    #[test]
    fn an_ipv6_client_is_its_64() {
        let key = |s: &str| client_key(s.parse().unwrap());
        assert_eq!(key("2001:db8:1:2::1"), key("2001:db8:1:2:ffff::9"));
        assert_ne!(key("2001:db8:1:2::1"), key("2001:db8:1:3::1"));
        assert_eq!(key("::ffff:203.0.113.7"), "203.0.113.7");
        assert_eq!(key("203.0.113.7"), "203.0.113.7");
    }
}
