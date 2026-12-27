//! Reproducible benchmark, not run by default:
//!
//! ```sh
//! cargo test --release -p tallyset-server --test bench -- --ignored --nocapture
//! ```
//!
//! `TALLYSET_BENCH_CONSUMERS` (default 500) sets the fleet size. Results go to standard output as
//! Markdown rows for docs/benchmarks.md.

mod common;

use common::Server;
use serde_json::json;
use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant};
use tallyset_server::Settings;

fn percentiles(mut v: Vec<Duration>) -> String {
    v.sort();
    let at = |p: f64| v[((v.len() as f64 * p).ceil() as usize).saturating_sub(1).min(v.len() - 1)];
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    format!("{:.1} | {:.1} | {:.1} | {:.1}", ms(at(0.50)), ms(at(0.95)), ms(at(0.99)), ms(*v.last().unwrap()))
}

fn parallel<T: Send + 'static>(threads: usize, f: impl Fn(usize) -> T + Send + Sync + 'static) -> Vec<T> {
    let f = Arc::new(f);
    (0..threads)
        .map(|i| {
            std::thread::spawn({
                let f = f.clone();
                move || f(i)
            })
        })
        .collect::<Vec<_>>()
        .into_iter()
        .map(|h| h.join().unwrap())
        .collect()
}

#[test]
#[ignore = "benchmark: run explicitly with --ignored --nocapture"]
fn benchmark() {
    let n: usize = std::env::var("TALLYSET_BENCH_CONSUMERS").ok().and_then(|v| v.parse().ok()).unwrap_or(500);
    let workers = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    let s = Arc::new(Server::start_with_workers(Settings { rate_limit_per_minute: 0, ..Settings::default() }, workers));
    let token = Arc::new(s.fixture("production"));
    println!("| Measure | p50 ms | p95 ms | p99 ms | max ms |\n|---|---|---|---|---|");

    // 1. Publishing, one operator, sequential (validation, canonical form, hash, durable commit).
    let mut lat = Vec::new();
    for i in 0..200i64 {
        let t = Instant::now();
        let r = s.publish("production", json!({"port": i + 1, "mode": "safe"}), Some(i));
        lat.push(t.elapsed());
        assert_eq!(r.status, 201, "{}", r.text);
    }
    println!("| Publish (200 sequential) | {} |", percentiles(lat));

    // 2. Fan-out: n consumers long-poll; one publish; time until each has the new version.
    s.register(&token, "probe");
    let head = s.desired(&token, "probe", None, 0).body["version_id"].as_i64().unwrap();
    let ready = Arc::new(Barrier::new(n + 1));
    let handles: Vec<_> = (0..n)
        .map(|i| {
            let (s, token, ready) = (s.clone(), token.clone(), ready.clone());
            std::thread::spawn(move || {
                let id = format!("i-{i}");
                s.register(&token, &id);
                ready.wait();
                let r = s.desired(&token, &id, Some(head), 55);
                let at = Instant::now();
                assert_eq!(r.status, 200, "{}", r.text);
                (id, r.body, at)
            })
        })
        .collect();
    ready.wait();
    std::thread::sleep(Duration::from_secs(2)); // let every long poll reach the server
    let t0 = Instant::now();
    assert_eq!(s.publish("production", json!({"port": 9999, "mode": "fast"}), None).status, 201);
    let delivered: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    println!("| Publish → delivered to all {n} waiting consumers | {} |", percentiles(delivered.iter().map(|d| d.2 - t0).collect()));

    // 3. Adoption reports: every consumer reports delivered, applied, confirmed (16 clients).
    let delivered = Arc::new(delivered);
    let t = Instant::now();
    let lat: Vec<Duration> = parallel(16, {
        let (s, token, delivered) = (s.clone(), token.clone(), delivered.clone());
        move |w| {
            let mut lat = Vec::new();
            for (id, d, _) in delivered.iter().skip(w).step_by(16) {
                for state in ["delivered", "applied", "confirmed"] {
                    let t = Instant::now();
                    assert_eq!(s.report(&token, id, d, state).status, 200);
                    lat.push(t.elapsed());
                }
            }
            lat
        }
    })
    .into_iter()
    .flatten()
    .collect();
    let rate = lat.len() as f64 / t.elapsed().as_secs_f64();
    println!("| Adoption report ({} reports, 16 clients; {rate:.0}/s) | {} |", lat.len(), percentiles(lat));

    // 4. Polls that answer at once (a consumer catching up), 16 clients × 100.
    let t = Instant::now();
    let lat: Vec<Duration> = parallel(16, {
        let (s, token) = (s.clone(), token.clone());
        move |w| {
            (0..100)
                .map(|_| {
                    let t = Instant::now();
                    assert_eq!(s.desired(&token, &format!("i-{w}"), None, 0).status, 200);
                    t.elapsed()
                })
                .collect::<Vec<_>>()
        }
    })
    .into_iter()
    .flatten()
    .collect();
    let rate = lat.len() as f64 / t.elapsed().as_secs_f64();
    println!("| Desired, immediate answer (1600 requests, 16 clients; {rate:.0}/s) | {} |", percentiles(lat));

    // 5. The dashboard's consumer list for the whole fleet.
    let lat = (0..20)
        .map(|_| {
            let t = Instant::now();
            assert_eq!(s.consumers("production")["consumers"].as_array().unwrap().len(), n + 1);
            t.elapsed()
        })
        .collect();
    println!("| Consumer list, {n} consumers (20 sequential) | {} |", percentiles(lat));

    // 6. Publishing with the fleet registered: adds the check against the schema they declared.
    let lat = (0..50i64)
        .map(|i| {
            let t = Instant::now();
            let r = s.publish("production", json!({"port": 20_000 + i, "mode": "safe"}), None);
            assert_eq!(r.status, 201, "{}", r.text);
            assert_eq!(r.body["consumer_checks"][0]["consumers"], n as i64 + 1);
            t.elapsed()
        })
        .collect();
    println!("| Publish with {n} consumers checked (50 sequential) | {} |", percentiles(lat));
    // 7. The same immediate polls while a rollout is open: each answer is decided per instance.
    let r = s.post(
        "/api/v1/projects/p/apps/web/envs/production/rollouts",
        &s.admin,
        json!({"content": json!({"port": 7, "mode": "fast"}).to_string(), "message": "bench", "steps": [50, 100], "hold_seconds": 3600}),
    );
    assert_eq!(r.status, 201, "{}", r.text);
    let t = Instant::now();
    let lat: Vec<Duration> = parallel(16, {
        let (s, token) = (s.clone(), token.clone());
        move |w| {
            (0..100)
                .map(|_| {
                    let t = Instant::now();
                    assert_eq!(s.desired(&token, &format!("i-{w}"), None, 0).status, 200);
                    t.elapsed()
                })
                .collect::<Vec<_>>()
        }
    })
    .into_iter()
    .flatten()
    .collect();
    let rate = lat.len() as f64 / t.elapsed().as_secs_f64();
    println!("| Desired during a rollout (1600 requests, 16 clients; {rate:.0}/s) | {} |", percentiles(lat));
    println!("\nserver worker threads: {workers}; client: one new HTTP/1.1 connection per request");
}
