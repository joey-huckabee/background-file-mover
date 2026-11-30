# Bounded pre-effect SQLite retry and error shutdown

User authorization: 2026-11-30 Task B, after #132. Implementation for coordinator
validation; no local Rust execution, production qualification or deployment claim.

## Cause and policy

The coordinator observed cancellation settlement fail with SQLite database locked
in 5/30 parallel runs, followed by daemon exit 0. The writer's busy timeout remains
250 ms. The affected test opened another Store writer while the daemon ran; it
now stops the daemon before its synthetic offline cancellation and restarts only
after that Store closes. Operator actions otherwise stay on the single writer;
ReadStore cannot authorize effects.

Audited pre-effect idempotent operations retry SQLite primary BUSY/LOCKED codes,
including their extended variants, with fresh Store calls/transactions. Nothing
matches error text. I/O, corruption, protocol and other SQLite errors fail
immediately. The policy lives in `mover-store/src/pre_effect_retry.rs`; the
`file-mover/src/lib.rs` wrapper applies a five-second budget outside the writer
thread and submits a warning for every BUSY/LOCKED, including exhaustion. Enabled
logging's ordinary coalescing and drop counters still apply; OFF prints every
warning. Backoff is 100, 200, 400, then at most 500 ms, checking stop at most every
20 ms during the pause. Stop aborts backoff without another attempt.

No retry begins after the elapsed budget. This is not a hard bound on a Store
call already waiting on the owner or kernel; in the usual lock case the unchanged
250 ms SQLite wait can carry the last call past the retry budget. Guard/lifetime
ownership remains until actual thread exit. Busy exhaustion is fatal. No payload
operation is inside this retry helper, and no post-effect persistence is retried.

## All 16 original delivery-stop sites in lib.rs

| Stage / Store operation | Classification | Policy |
|---|---|---|
| Instance-guard validation | Safety/identity failure | Fatal, no retry |
| `settle_cancellations` | Pre-effect, transactional/idempotent settlement | Bounded BUSY/LOCKED retry |
| `next_deletion_target` | Pre-effect retained-source discovery | Bounded BUSY/LOCKED retry |
| `finish_deletion_target` | Post-effect result persistence | Fatal, no retry |
| `next_destination_deletion` / `next_automatic_cleanup` | Pre-effect discovery, one original stop site | Bounded BUSY/LOCKED retry per call |
| `automatic_cleanup_eligible` | Pre-effect eligibility | Bounded BUSY/LOCKED retry |
| `finish_automatic_cleanup` / `finish_destination_deletion` | Post-effect result persistence, one original stop site | Fatal, no retry |
| `next_source_cleanup` | Pre-effect discovery | Bounded BUSY/LOCKED retry |
| `source_cleanup_eligible` | Pre-effect eligibility | Bounded BUSY/LOCKED retry |
| `finish_source_cleanup` | Post-effect result persistence | Fatal, no retry |
| `is_delivery_candidate` | Pre-effect eligibility | Bounded BUSY/LOCKED retry |
| `destination_binding_refused` | Post-worker result persistence | Fatal, no retry |
| `delivery_failed_with_kind` | Post-worker capacity/failure persistence | Fatal, no retry |
| `delivery_deferred` | Post-worker deferral persistence | Fatal, no retry |
| `delivery_failed` | Post-worker failure persistence | Fatal, no retry |
| `delivery_candidates` | Pre-effect delivery discovery | Bounded BUSY/LOCKED retry |

Totals: eight pre-effect stop sites, seven post-worker/result persistence sites,
one guard failure. Additionally, `record_problem` previously logged an error and
continued; it now stops fatally, with no retry. No subsequent delivery starts
after an earlier fatal cleanup failure. Retry never repeats a child operation,
publication, deletion or source removal. Eligibility is still rechecked after
taking the relevant ownership/removal token; token lifetime is unchanged.

## Lifecycle and exit behavior

Each fatal path requests failure under the lifecycle mutex, which also serializes
stop with TLS activation/admission. The first constant failure stage and first
monotonic shutdown deadline survive subsequent errors, stop requests and Drop.
Raw error text, source paths and credentials do not enter lifecycle state.
Existing status `message` exposes `service failure: <stage>` while the owner is
alive, including during ShutdownIncomplete. Status/stop report an unsuccessful
lifecycle result (CLI exit 2) rather than reporting clean success.

After actual readers, workers and TLS threads have joined, the serve result
propagates failure to main (daemon exit 1). Requested clean stop stays exit 0.
The same accounting covers reader poison/panics, TLS executor fail-closed paths,
control listener failure, unexpected claim-thread exit, thread-start failure,
source-space sequence exhaustion and observed join panics. Routine protocol or
authentication refusal is not a daemon failure. No connection is reopened and
no custody is released to turn a failure into apparent success. The reason is
in-memory, not a new database record or durable post-exit status receipt.

## Regression evidence and limits

Added tests, **not run in the cloud**:

- `cancellation_settlement_retries_busy_then_recovers_without_repeating_effects`:
  a real second SQLite connection holds BEGIN IMMEDIATE; the first settlement
  must return BUSY before the retry callback releases the lock. The production
  helper then settles once, records Cancelled, and repeat settlement changes zero.
  This deliberate isolated lock fixture is not a second live daemon writer.
- Retry-policy unit tests: primary/extended BUSY/LOCKED only, exhausted budget,
  no retry of corruption, and stop during backoff without another operation.
- `error_stop_preserves_first_reason_and_deadline_through_clean_stop`: later
  stop/errors cannot erase the reason, reset the deadline or change failure to
  success; an ordinary requested stop remains successful.
- `delivery_guard_error_stops_the_daemon_with_nonzero_exit`: alter only a
  disposable live fixture's guard mode, require daemon exit 1 and the expected
  constant failure-stage stderr line. No qualification hook or bypass is added.

Coordinator Cargo fmt, Clippy, relevant unit/API suites and both SLES CI modes
remain required. Tests target the policy, real settlement lock recovery and one
real fatal daemon exit, not an exhaustive reproduction of every fatal site.
