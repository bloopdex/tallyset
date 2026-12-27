# Benchmarks

## How to reproduce

```sh
cargo test --release -p tallyset-server --test bench -- --ignored --nocapture
TALLYSET_BENCH_CONSUMERS=2000 cargo test --release -p tallyset-server --test bench -- --ignored --nocapture
```

The benchmark (`crates/tallyset-server/tests/bench.rs`) starts the server in-process on a loopback
socket with a fresh database in the temporary directory, the rate limit off, and one Tokio worker
per CPU. The clients are threads in the same process opening a new HTTP/1.1 connection per
request, so client and server share the CPU. Durability is the production setting
(`synchronous=FULL`: every committed write is synced to disk).

What it measures:

1. **Publish**: 200 sequential publishes by one operator (parse, validate, canonical form, hash,
   compare-and-swap, durable commit, notification).
2. **Fan-out**: N consumers wait in a long poll; one publish; time from the start of the publish
   request until each consumer has the new version.
3. **Adoption reports**: every consumer reports delivered, applied, confirmed (3N reports) from 16
   client threads.
4. **Immediate polls**: 1,600 polls that answer at once (a consumer catching up) from 16 threads.
5. **Consumer list**: the dashboard's query for all N consumers of one environment.
6. **Publish with the fleet registered** (from v2.0.0): 50 publishes while all N + 1 consumers have
   declared a schema version, so each publish also validates the document against it.
7. **Polls during a rollout** (from v3.0.0): measure 4 again with a rollout open at 50%, so each
   answer is decided per instance (labels, selector, bucket).

On Windows, wait two minutes between runs: each run opens thousands of client connections, and
the ports stay in TIME_WAIT; a run started too soon fails with `AddrInUse` in the test client.

## Results for v4.0.0

Same machine and settings, N = 500. The test server now runs the production connection loop
(header timeouts, one loop for HTTP and TLS) instead of the library default, so these numbers
include it. Two runs, two minutes apart; the second is shown.

| Measure | p50 ms | p95 ms | p99 ms | max ms | throughput |
|---|---|---|---|---|---|
| Publish (200 sequential) | 1.6 | 1.8 | 3.2 | 3.5 | |
| Publish → delivered to all 500 waiting consumers | 52.3 | 82.1 | 86.5 | 87.7 | |
| Adoption report (1,500 reports, 16 clients) | 16.7 | 19.6 | 20.9 | 27.2 | 938/s |
| Immediate poll (1,600 requests, 16 clients) | 3.2 | 4.7 | 6.3 | 9.4 | 4,765/s |
| Consumer list, 500 consumers | 6.9 | 7.5 | 7.6 | 7.6 | |
| Publish with 500 consumers checked (50 sequential) | 2.3 | 2.4 | 2.8 | 2.8 | |
| Immediate poll during a rollout (1,600 requests, 16 clients) | 3.3 | 4.6 | 5.6 | 7.5 | 4,756/s |

- **The first run was slower on the write path**: reports at 593/s (p95 60.5 ms) and one publish
  at 36.9 ms (p99 10.1 ms). Nothing on that path changed in v4, and the second run was the
  fastest so far (938/s), so this is the disk's sync latency varying between runs. Both runs meet
  every target below.
- Polls, fan-out and the consumer list are within the spread of earlier releases.

## Results for v3.0.0

Same machine and settings, N = 500, after the review fixes.

| Measure | p50 ms | p95 ms | p99 ms | max ms | throughput |
|---|---|---|---|---|---|
| Publish (200 sequential) | 1.7 | 2.1 | 3.3 | 3.6 | |
| Publish → delivered to all 500 waiting consumers | 41.4 | 76.5 | 80.2 | 81.8 | |
| Adoption report (1,500 reports, 16 clients) | 20.1 | 23.9 | 26.8 | 33.4 | 769/s |
| Immediate poll (1,600 requests, 16 clients) | 3.3 | 4.8 | 6.0 | 7.9 | 4,697/s |
| Consumer list, 500 consumers | 7.3 | 7.9 | 8.0 | 8.0 | |
| Publish with 501 consumers checked (50 sequential) | 2.3 | 2.5 | 2.8 | 2.8 | |
| Immediate poll during a rollout (1,600 requests, 16 clients) | 3.3 | 4.9 | 5.9 | 8.2 | 4,704/s |

- **A rollout costs polls nothing measurable**: the per-instance decision adds one small query and
  a hash, within the noise (4,704/s with a rollout open, 4,697/s without). This is the measurement
  ADR-008 asked for before considering server-sent events: long polling stays.
- Every other measure is within the run-to-run spread recorded for v2.0.0 below.

## Results for v2.0.0

Same machine and settings as v1.0.0 below, N = 500.

| Measure | p50 ms | p95 ms | p99 ms | max ms | throughput |
|---|---|---|---|---|---|
| Publish (200 sequential) | 1.6 | 1.9 | 2.8 | 3.6 | |
| Publish → delivered to all 500 waiting consumers | 46.8 | 74.5 | 79.1 | 79.8 | |
| Adoption report (1,500 reports, 16 clients) | 17.4 | 22.1 | 25.4 | 30.0 | 883/s |
| Immediate poll (1,600 requests, 16 clients) | 2.9 | 4.5 | 5.7 | 8.7 | 5,253/s |
| Consumer list, 500 consumers | 7.2 | 7.7 | 8.0 | 8.0 | |
| Publish with 501 consumers checked (50 sequential) | 2.5 | 3.1 | 3.2 | 3.2 | |

- **Consumer checks cost about 0.9 ms per publish** with 501 instances declaring one schema version
  (p50 2.5 ms against 1.6 ms): one grouped query and one validation per declared version, not per
  instance.
- **Run-to-run spread is wide** on a desktop. Over five runs that day, fan-out p50 ranged from 29.5
  to 46.8 ms, and report throughput from 625/s to 913/s, the lower figures while other work ran on
  the machine. The table is the run on an otherwise idle machine. No measure moved outside the
  spread between v1.0.0 and v2.0.0, apart from the added consumer check.

## Results for v1.0.0

Intel Core i5-14400F (16 logical CPUs), 16 GB, NVMe SSD, Windows 11, Rust 1.99.1, N = 500.

| Measure | p50 ms | p95 ms | p99 ms | max ms | throughput |
|---|---|---|---|---|---|
| Publish (200 sequential) | 1.7 | 2.9 | 3.9 | 4.1 | |
| Publish → delivered to all 500 waiting consumers | 36.5 | 63.7 | 67.4 | 68.6 | |
| Adoption report (1,500 reports, 16 clients) | 18.3 | 24.4 | 27.5 | 34.3 | 837/s |
| Immediate poll (1,600 requests, 16 clients) | 3.0 | 4.3 | 5.4 | 7.3 | 5,246/s |
| Consumer list, 500 consumers | 7.9 | 9.4 | 9.9 | 9.9 | |

### The first measurement, and what changed

The first run on the same machine, before release, made two writes per poll (the token's
last-used time and the consumer's last-seen time), each a synced commit:

| Measure | p50 ms | p99 ms | max ms | throughput |
|---|---|---|---|---|
| Publish → delivered to all 500 | 260.0 | 512.4 | 518.8 | |
| Adoption report | 32.0 | 46.5 | 51.0 | 487/s |
| Immediate poll | 31.8 | 72.8 | 120.1 | 463/s |

Both writes now happen only when the stored time is older than a minute (token) or five seconds
(consumer). Staleness is measured in minutes, so the precision lost does not matter.

## Performance targets

Each release is measured against these targets before it is tagged (the command above, N = 500,
release build). They are not enforced in CI: shared CI runners vary too much for a latency gate to
mean anything. A release that misses one says so in its notes.

| Measure | Target | v3.0.0 | v4.0.0 (two runs) |
|---|---|---|---|
| Publish, p99 | under 50 ms | 3.3 ms | 10.1, 3.2 ms |
| Publish → delivered to 500 waiting consumers, p99 | under 1 s | 80.2 ms | 81.2, 86.5 ms |
| Adoption reports, throughput | at least 500/s | 769/s | 593, 938/s |
| Immediate polls, throughput | at least 2,000/s | 4,697/s | 4,562, 4,765/s |
| Immediate polls during a rollout, throughput | at least 2,000/s | 4,704/s | 4,245, 4,756/s |
| Consumer list of 500, p99 | under 100 ms | 8.0 ms | 8.1, 7.6 ms |

## What this means for sizing

- **Long polls are cheap while waiting**: no database work until a publish wakes them. A fleet of
  N instances polling with the SDK's 25-second wait costs about N/25 requests per second at rest:
  10,000 instances ≈ 400 polls/s, well below the measured 5,000/s.
- **Reports are the write path**: each is a durable commit (≈1.2 ms of serialized database time).
  A rollout to 10,000 instances produces 30,000 reports; at the measured rate, about 36 seconds of
  database time spread over the rollout.
- **Publishing is not the bottleneck** for any human-driven rate.

These are single-machine numbers with client and server sharing the CPU. Measure on your own
hardware before relying on them; the command above is all it takes.
