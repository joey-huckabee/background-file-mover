# Increment 173: database display read pool

The approved [read-pool design](DATABASE-READ-POOL-DESIGN.md) separates display
queries from the single command writer. The rollout consists of
[PR #123](https://github.com/joey-huckabee/background-file-mover/pull/123)
(pool, guarded fast-check opens, configuration, transaction budgets and lifetime
ownership), [PR #127](https://github.com/joey-huckabee/background-file-mover/pull/127)
(direct async display dispatch), and
[PR #128](https://github.com/joey-huckabee/background-file-mover/pull/128)
(sustained-load status-poll measurements). This documentation completes rollout
step 3's operator instructions and architecture update; it adds no runtime code.

## Behavior

`database_readers` is always on, defaults to 2 and accepts 1–8. Each reader owns a
read-only connection and a bounded queue; at most 2N queries are queued/running.
Any reader-open or validation failure fails startup without writer fallback.
The writer performs full startup validation once; readers perform guarded fast
identity/schema/build/WAL checks and a real read transaction, without repeating
retained-content scans. Each request checks the guard and runs one consistent
read transaction, with a two-second request deadline and a one-second active
transaction cancellation budget. Readers close before the writer and guard
release. No dependency, state schema or public reply shape changes.

Status/detail, history pages, retention and file-name search dispatch directly
to ReadStore. Settings and SSE progress snapshots remain in memory. All actions,
producer replays, claims, deliveries, cleanup, retries and every effect-authorizing
read remain on the single writer. A query result may only be displayed, never
used to authorize an effect. Producer claim-lane fairness is explicitly deferred.
See the [operator instructions](RUST-OPERATOR-GUIDE.md#database-display-readers)
and [architecture diagram](ARCHITECTURE.md).

## Coordinator measurements

Coordinator-supplied results, recorded 2026-11-28: local WSL debug builds with
the gate SQLite flags, **not SLES measurements**. Five sustained-load status-poll
runs were attempted on each side. The comparison labels below preserve the
coordinator's configurations: BEFORE = main + #128; AFTER = #127 + #128.

| Status-poll metric | BEFORE | AFTER |
|---|---|---|
| p50 | 26–44 ms | About 4.7 ms |
| p95 | 196–255 ms | 6.1–6.6 ms |
| p99 | 299–410 ms | 7.2–8.2 ms |
| Maximum | Up to 2.003 s | 8–43 ms |
| `storage_unavailable` | 1 of 5 runs failed with this response | Zero over about 3,280 samples in 4 runs |
| Other run outcome | No additional outcome supplied | The fifth run failed on separate producer-lane `handoff_pending` (deferred fairness item) |

The measured display latency falls substantially after moving reads off the
writer queue. The four measured AFTER runs meet the zero-`storage_unavailable`
criterion; this is not a claim that all five complete load tests passed.
`service_busy` counts were not supplied with this summary, so no zero count is
inferred. The design still requires zero such refusals in ordinary loaded
polling; deliberate pool saturation may return `service_busy`.

The coordinator reports **SLES CI passed on #127 and #128**. That reported CI
status is separate from the local WSL latency figures; no SLES latency figures
or new qualification-pack result are asserted here.

## Checks and limits

This docs-only follow-up checks Markdown links, SVG XML, trace consistency and
whitespace. No Cargo build/test, SLES gate, real service or operational state is
run by the worker. The measurements above are the coordinator's results.

These are bounded local WSL observations, not deployment, production-storage or
release qualification. They do not establish latency on other hosts, under
arbitrary overload or blocked kernel I/O, and do not resolve producer-lane
fairness. The dedicated continuous-poller WAL checkpoint-starvation/recovery
measurement and the design's other unreported measurements remain unclaimed;
status latency alone cannot prove checkpoint recovery or a WAL-size bound.
All eight FR release gates remain open; production NFS and deployment are not
authorized by this increment.
