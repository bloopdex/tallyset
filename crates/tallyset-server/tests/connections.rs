//! How the production connection loop treats idle, slow and stalled clients. The header timeout is
//! 1 s here instead of 30 s; everything else is the code `tallyset serve` runs.

mod common;

use common::Server;
use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};
use tallyset_server::Settings;

const LIMIT: Duration = Duration::from_secs(1);

fn server() -> Server {
    Server::start_full(Settings::default(), 2, LIMIT, None)
}

fn connect(s: &Server) -> TcpStream {
    let addr: SocketAddr = s.base.split("://").nth(1).unwrap().parse().unwrap();
    TcpStream::connect(addr).unwrap()
}

/// Reads (writing `drip` every 100 ms, if given) until the server closes `c`.
/// Returns how long that took and what the server sent.
fn until_closed(c: &mut TcpStream, drip: Option<&[u8]>, give_up: Duration) -> (Duration, String) {
    let started = Instant::now();
    c.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
    let (mut got, mut buf) = (Vec::new(), [0u8; 4096]);
    while started.elapsed() < give_up {
        if let Some(d) = drip
            && c.write_all(d).is_err()
        {
            return (started.elapsed(), String::from_utf8_lossy(&got).into());
        }
        match c.read(&mut buf) {
            Ok(0) => return (started.elapsed(), String::from_utf8_lossy(&got).into()),
            Ok(n) => got.extend_from_slice(&buf[..n]),
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(_) => return (started.elapsed(), String::from_utf8_lossy(&got).into()), // reset
        }
    }
    panic!("connection still open after {give_up:?}; received {:?}", String::from_utf8_lossy(&got));
}

fn within_limit(took: Duration) {
    assert!(took >= LIMIT - Duration::from_millis(200) && took < LIMIT * 4, "closed after {took:?}");
}

#[test]
fn a_connection_that_sends_nothing_is_closed() {
    let s = server();
    let (took, got) = until_closed(&mut connect(&s), None, Duration::from_secs(10));
    within_limit(took);
    assert!(!got.contains("200 OK"), "{got}");
}

#[test]
fn headers_dripped_slowly_are_cut_off_at_the_limit() {
    let s = server();
    let mut c = connect(&s);
    c.write_all(b"GET /healthz HTTP/1.1\r\nHost: t\r\n").unwrap();
    let (took, got) = until_closed(&mut c, Some(b"X-Slow: 1\r\n"), Duration::from_secs(10));
    within_limit(took);
    assert!(!got.contains("200 OK"), "the request never completed: {got}");
}

#[test]
fn a_keep_alive_connection_left_idle_is_closed() {
    let s = server();
    let mut c = connect(&s);
    c.write_all(b"GET /healthz HTTP/1.1\r\nHost: t\r\n\r\n").unwrap();
    let (took, got) = until_closed(&mut c, None, Duration::from_secs(10));
    assert!(got.starts_with("HTTP/1.1 200 OK"), "{got}");
    within_limit(took);
}

#[test]
fn a_body_dripped_slowly_is_cut_off() {
    let s = Server::start_full(Settings { request_deadline: LIMIT, ..Settings::default() }, 2, Duration::from_secs(30), None);
    let mut c = connect(&s);
    c.write_all(b"POST /api/v1/session HTTP/1.1\r\nHost: t\r\nContent-Type: application/json\r\nContent-Length: 100000\r\n\r\n{").unwrap();
    let (took, got) = until_closed(&mut c, Some(b" "), Duration::from_secs(10));
    within_limit(took);
    assert!(got.starts_with("HTTP/1.1 408"), "{got}");
}

#[test]
fn a_long_poll_outlasts_the_header_limit() {
    let s = server();
    let token = s.fixture("production");
    assert_eq!(s.publish("production", serde_json::json!({"port": 443}), None).status, 201);
    s.register(&token, "i-1");
    let have = s.desired(&token, "i-1", None, 0).body["version_id"].as_i64();
    let started = Instant::now();
    let r = s.desired(&token, "i-1", have, 3);
    assert_eq!(r.status, 204, "{}", r.text);
    assert!(started.elapsed() >= Duration::from_millis(2900), "the poll waited {:?}", started.elapsed());
}

#[test]
fn many_idle_connections_neither_block_service_nor_linger() {
    let s = server();
    let mut idle: Vec<TcpStream> = (0..200).map(|_| connect(&s)).collect();
    let started = Instant::now();
    assert_eq!(s.req("GET", "/healthz", None, None).status, 200);
    assert!(started.elapsed() < Duration::from_secs(1), "a request waited {:?} behind idle connections", started.elapsed());
    std::thread::sleep(LIMIT * 2);
    let started = Instant::now();
    for c in &mut idle {
        until_closed(c, None, Duration::from_secs(5));
    }
    assert!(started.elapsed() < Duration::from_secs(5), "every idle connection was released");
    assert_eq!(s.req("GET", "/healthz", None, None).status, 200);
}

#[test]
fn a_stalled_tls_handshake_is_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    std::fs::write(dir.path().join("cert.pem"), cert.cert.pem()).unwrap();
    std::fs::write(dir.path().join("key.pem"), cert.signing_key.serialize_pem()).unwrap();
    let tls = tallyset_server::tls_config(&dir.path().join("cert.pem"), &dir.path().join("key.pem")).unwrap();
    let s = Server::start_full(Settings::default(), 2, LIMIT, Some(tls));
    let (took, got) = until_closed(&mut connect(&s), None, Duration::from_secs(10));
    within_limit(took);
    assert!(got.is_empty(), "{got}");
}

#[test]
fn behind_a_trusted_proxy_each_client_has_its_own_rate_limit() {
    let local: std::net::IpAddr = "127.0.0.1".parse().unwrap();
    let limited = |trusted: Vec<std::net::IpAddr>| {
        let s = Server::start_with(Settings { rate_limit_per_minute: 3, trusted_proxies: trusted, ..Settings::default() });
        let get = |client: &str| s.req_h("GET", "/healthz", None, None, &[("x-forwarded-for", client)]).status;
        let first: Vec<u16> = (0..4).map(|_| get("203.0.113.1")).collect();
        (first, get("203.0.113.2"))
    };
    assert_eq!(limited(vec![local]), (vec![200, 200, 200, 429], 200), "the proxy names each client");
    // Without the flag the header is the client's own claim: everyone behind it shares one limit.
    assert_eq!(limited(vec![]), (vec![200, 200, 200, 429], 429));
}
