# PR #132: blocking loaded-progress investigation

Status: **unresolved; do not merge**. Coordinator results after `7ba11eb` plus
fmt, combined locally with #120: 0/20 accepted. Unit tests and Clippy pass,
but those results do not establish real-service timer or delivery progress.

## What the production source establishes

The claim thread constructs one `missing_retry::Retry` outside its loop. Each
iteration checks `due`, runs a due pass, then handles at most one producer item.
`Handle::next` caps its timed condition-variable wait at 100 ms and rechecks its
deadline before selection. `Retry::due` includes discovery every two seconds,
independently of per-job backoff; `touched` only reschedules the returned job ID.
There is no per-item construction resetting this state. These facts do not
support identifying an unbounded condvar wait, perpetually false discovery due,
or a reset alternation state as the demonstrated cause.

A job remaining Pending does **not** establish that its retry pass never ran.
Discovery can wait on the writer, a discovered job can be in backoff, or a pass
can wait in a Store call or supervised child before recording any claim. The
previous deadline-unit tests do not distinguish these cases. Moving another
condition without that attribution would repeat the earlier speculative fix.

This follow-up adds bounded **debug-level** events at the actual dispatch loop,
retry discovery/visit/observe/claim boundaries and final manifest publication /
phase-4 persistence. It changes no scheduling, retry/backoff/settle budget,
custody step, operator action, deadline or test assertion. Logging OFF retains
its output and creates no logger; enabled debug uses the existing bounded,
nonblocking logger. Events carry constant codes and numeric job/file indices,
never request bodies, source names, credentials, certificates or keys.

## Exact next local experiment

Use the same disposable WSL combined branch (#132 + updated #120), audited
service executable and gate SQLite flags as the failed runs. Enable the existing
test logging selector for a diagnostic run, retaining the full failure output:

```sh
FILE_MOVER_TEST_LOGGING_LEVEL=debug cargo test -p file-mover --test api sustained_sender_load::timer_retries_do_not_starve_under_sustained_sender_load -- --exact --nocapture --test-threads=1
```

This assumes the coordinator's usual fixture/executable environment is already
set; it is not a replacement for the gate setup. Preserve #117's captured
stderr and full status JSON. One failing trace is more useful than another
20-run count without operation attribution. Debug logging changes the experiment;
a diagnostic pass is not acceptance, which still requires the original OFF runs.

| Last positive events around the stall | What to examine next |
|---|---|
| `claim_producer_started` without `claim_producer_finished` | The active producer operation has not returned; the next timer turn cannot preempt it. |
| `claim_timer_pass_started`, then `retry_discovery_started`, without discovery finish | Writer-side discovery/Store completion, rather than queue waiting. |
| Discovery finished, repeated `retry_job_not_due` | Per-job due/backoff scheduling; distinguish it from thread starvation. |
| `retry_job_started`, `retry_snapshot_started`, without snapshot finish | Writer status read or unavailable snapshot. |
| `retry_observe_started` without corresponding finish | The observation child exchange. |
| `retry_claim_started` without corresponding finish | Stable-claim child exchanges or their authoritative Store admission/receipts. |
| Repeated pass/job finish events but no claims | A gate, stability observation or backoff is preventing progress; use the existing refusal diagnostics and job/file indices. |
| `manifest_publish_started` without receipt | Final manifest child operation/receipt path. |
| Publish receipt and `manifest_commit_store_started` without finish | Phase-4 Store persistence/owner completion. |

The logger coalesces events and may drop under contention/full sinks. Retain its
drop/coalescing summaries; absence of one line alone is not proof an operation
never ran. Use repeated positive boundaries and the supplied status snapshots.

## Seed phase 3

The sustained-load test waits for seed Committed **before** starting the senders.
The recurring seed failure therefore cannot be attributed to a full loaded
producer FIFO without additional evidence. Phase 3 records manifest publication
authorization, not commit: `delivery_worker::deliver_steps` must obtain the final
Manifest child receipt and persist phase 4. Neither operation uses the producer
queue or removal gate. `Session::read` keeps polling a live child until receipt
or stop; a read timeout alone does not end that operation. The new events split
that wait from the subsequent Store persistence. No delivery fix is claimed.

## Remaining work and limits

Root-cause attribution, a regression driving the actual claim-thread loop that
fails on `7ba11eb`, the corresponding fix, and unchanged 20/20 acceptance remain
**pending**. Do not treat a scheduler-only counterexample as that reproduction.
The worker cannot execute Cargo or the real service here. Portable contract,
trace and whitespace checks are run; no local Rust/WSL/SLES result is claimed.
