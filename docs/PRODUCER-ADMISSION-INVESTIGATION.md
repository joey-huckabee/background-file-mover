# PR #132: loaded-progress investigation

## Current evidence (coordinator report, 2026-11-30)

For code at `302d467` (unchanged by documentation head `4c36324`), the
coordinator reports:

| Check | Result |
|---|---|
| Unit tests | 143/143 passed |
| Full API suite, namespace, four threads | 149/149 passed |
| Full TLS suite | 35/35 passed |
| Isolated sustained-load test, logging OFF | 20/20 passed |
| CI production gate | Green |
| CI nfs-qualification gate | Green |
| Sustained-load test alongside full API suite, logging OFF | 10/10 passed; contention details below |

These are coordinator/CI results, not worker executions. They do not establish
production NFS qualification or close release gates. Only **logging-OFF** runs
count for this load acceptance: debug logging masked the failure (7/7 passed
with debug versus 10/20 with logging OFF in the earlier comparison).

### Additional contention run (coordinator, WSL)

At head `4c36324`, with the same product/test code as `302d467`, the sustained-load
test passed **10/10 with logging OFF** while the full API suite ran concurrently
(namespace, four test threads). On the eight-core WSL host, load averages rose
from 0.0 to **6.95 (one minute) / 5.96 (five minutes)**. There were zero timer
stalls, zero late-claim stalls and zero `recording_blocked` replies; all re-ask
confirmations finished within their budgets. The historical 0/20 failure no
longer reproduces at this tested contention level; its cause remains unattributed.

The concurrent API-suite run itself was **148/149**, not a full-suite pass:
`retries_respect_deadlines_cancellation_and_reset` failed with `ConnectionRefused`
at `api.rs:2471` when its test client connected under the double load. This is
an existing test, separate from the sustained-load test and its #132 assertions.
Do not count that suite run as 149/149 or attribute its connection failure to
the sustained test's timer/admission assertions. The earlier full API 149/149
result in the table remains separate evidence.

## Attribution and open risks

Do **not** credit `7ba11eb` with fixing timer starvation. Its reorder did not
change steady-state alternation: the previous loop also handled at most one
producer and one due retry pass per iteration. `Retry::wait` has a ten-millisecond
floor. The 0/20 batch ran **on `7ba11eb`**, so that batch is not evidence of its
success. Scheduler-only tests did not reproduce the real-service stalls.

The passes preceding the additional contention run were better explained by
test corrections and lighter machine load, rather than a demonstrated scheduling
fix: `554d0a5` shares six wire slots, including confirmations, rather than
introducing a seventh producer; `b1ea874` gives each recorder its own twenty-second
confirmation budget and supplies the missing TLS test payload. Passing results
must not be used to assign a root cause retrospectively.

**Open P2 risk — the 0/20 timer-starvation batch remains unattributed.** It
included no timer-driven handoff and ten-second no-claim-progress failures while
producer work progressed. Hypotheses still requiring evidence are:

- Discovery scans every job with a claim or missing row and loads those jobs on
  the writer before filtering Ready202 jobs (`mover-store/src/missing_retry.rs`,
  `missing_retry_jobs`). Each subsequent due-job visit also calls writer-side
  `store.status` (`file-mover/src/missing_retry.rs`, `visit`). Discovery and these
  per-visit reads could delay reaching late files despite loop alternation.
- Supervised child exchanges could stall under CPU contention, delaying a pass
  or producer operation without violating the loop's alternation order.

Neither hypothesis is proved. Preserve the failed evidence and use logging-OFF
captures for any recurrence; a debug-only pass is not a resolution.

**Open seed phase-3 stall:** recurring before the sender load starts, not
FIFO-related. Final manifest child receipt or phase-4 writer persistence still
needs attribution; no delivery fix is claimed. See [Seed phase 3](#seed-phase-3).

**Pre-existing P3 — admin-delete `storage_unavailable`:** the #121 observer
reply-deadline issue, not a #132 admission regression. Operator actions remain
serialized on the writer. The current full TLS suite passes; the earlier
occurrence is preserved below, without claiming its exact internal error was
captured.

## Follow-up at 31635fb: qualification and parallel-suite failures

### TLS allocation rendezvous: missing input, not just a short wait

The new `queued_native_tls_producers_preserve_admin_and_private_operator_capacity`
test called `admin_fixture`, which creates directories, configuration and an
account but **no payload**. It submitted `a` without calling `prepare_payload`.
The claim child therefore cannot reach `allocate_claim` / `claim_allocate`:
observation returns missing first. Increasing the rendezvous wait alone cannot
repair this fixture. The test now prepares the payload before submission and
uses the existing `client_timeout(10 s)` rendezvous margin, with service output
on failure. It still requires the actual ready marker, full producer capacity,
admin sign-in/detail and private operator health. A timeout is still a failure.

This case is compiled to skip without `nfs-qualification`; the production gate's
pass does **not** prove its paused allocation scenario. CI run 46319540251's
qualification failure is consistent with the absent input. The coordinator
now reports the corrected nfs-qualification gate green.

### Confirmation budget: per recorder, not four serial recorders together

The isolated OFF scenario passed 20/20. In the parallel API suite all four
confirmations returned 202, but their sequential custody validations took
roughly 3.6, 6.8, 4.8 and 5.1 seconds, plus initial back-pressure/client-slot wait.
A single shared twenty-second batch deadline falsely charged later recorders
for earlier recorders' validation. This is different from a recorder failing to
obtain its own 202 within twenty seconds.

The test now starts a **twenty-second budget per recorder**, immediately before
that recorder's first re-ask (including its client-slot wait and retries). This
matches the design's focused criterion that *every completed-job re-ask* gets
202 within its stated twenty-second fixture budget. The four re-asks remain
sequential: simultaneous sends cannot parallelize the sole claim worker's
custody checks and would consume more of the six wire slots. Neither product
deadlines nor this individual fixture budget are scaled. All six background
sender threads remain running; confirmations still replace one wire client,
never create a seventh. The sender lifetime covers four full confirmation
budgets after the load window plus five seconds, and the test ends senders early
when confirmations and the load window finish.

The pessimistic test ceiling consequently becomes about 160 seconds from load
start (45 seconds load + four times 20 seconds + five seconds sender margin +
30 seconds drain), plus fixture setup, rather than promising ninety seconds on
a contended host. This is an explicit test bound, not a throughput or production
fairness guarantee. The usual runtime need not grow: the reported replies were
already successful, and senders stop as soon as the confirmations finish. The
10-second late-claim no-progress check, handoff-before-load-end check, exact
identity/custody/commit audits, no-recording_blocked rule and strict status
poller are unchanged. A single recorder exceeding twenty seconds still fails.

### Admin delete 503: pre-existing observer-deadline issue (P3)

The failing assertion is the confirmed `POST /api/v2/admin/jobs/delete-data`,
not producer replay. The request first calls writer-side `RetryScope` through
`instance_scope`, then `Observation::DeleteStart` through `operator_reply`.
The latter's existing two-second deadline maps timeout/dropped response to
`storage_unavailable`; `delete_start_response` also maps a Store error to that
code. These paths, the session authorization gate, observer queue of eight,
single writer, and 250 ms SQLite busy timeout are unchanged from main. The
read pool intentionally does not run or authorize this mutation.

#132 adds bounded writer-side replay hints, so extra producer activity could
add writer work in general. However, this test finishes and commits its only
producer job, stops and restarts the daemon, and makes no further producer
submissions before deletion. Thus there is **no new producer/hint workload**
in that daemon at the failing step. The new source-removal lease is taken by
the subsequent removal worker, not by `DeleteStart` or its writer transaction;
it cannot directly produce this 503. The new admin TLS reservation can refuse
with `service_busy`, not this handler's `storage_unavailable`.

This is the pre-existing #121 observer-deadline issue (P3), not a #132
admission regression; see [test-flake analysis](TEST-FLAKE-ANALYSIS.md#storage_unavailable-product-path-versus-observed-attribution). Whether this occurrence was the
two-second observer deadline under CPU contention or a real Store error is
**not determined by the available response**. A public action timeout while
healthy is still a product availability concern; neither scaling the TLS
client timeout nor retrying the mutation would fix or explain it. Operator
actions remain on the writer, as approved. No production action behavior or
assertion is changed in this follow-up.

On failure the test now prints action elapsed time, response, service output
and job status, without resubmitting. Rerun the full TLS suite under the same
namespace/fixture configuration and retain `ADMIN_DELETE_FAILURE` output. An
approximately two-second response supports the deadline hypothesis; a fast
response points toward a Store error but is not proof. If it repeats without
an attributable service diagnostic, a separately approved writer/observer
error-stage diagnostic is needed to distinguish both writer operations and
SQLite errors. Do not treat an uncertain mutation as safe to retry.

## Historical investigation (superseded status, preserved evidence)

## Historical confirmation admission evidence and scope

The coordinator's next OFF batch passed 10/20; all ten failures were late-202
confirmation budget/finish failures. Debug passed 7/7 and masked the reproduction.
No timer-stall, seed phase-3 or recording_blocked failure was seen in that batch.
This narrows the current investigation; it does not retrospectively qualify the
earlier failed runs.

A concrete driver mismatch is visible in the source: six background senders run
while the monitor creates an independent seventh producer for confirmations.
The approved admission capacity is one active plus five waiting. `enqueue`
returns service_busy on Full **before** `try_ready_replay_hint`; such a rejected
re-ask cannot receive replay credit even when its job is Committed. When clients
that get 202 immediately reconnect, that seventh caller can repeatedly miss the
short entry window. FIFO and credit apply after admission; they grant no
persistent place across busy retries. Timer passes never modify replay credit.

This test uses prototype loopback, so native TLS job limits are not involved.
Prototype has eight global connections shared with its status/health requests,
but skips the native/protected six-producer connection semaphore. It can thus
create seven producer contenders for the six places in the claim lane. The
native path can reject a seventh caller even earlier at its connection limit.

A known unstarted expiry takes up to eight seconds and returns service_busy;
an admitted/uncertain request can take the existing ten-second reply budget.
The test compresses 503 backoff to 20–100 ms (it does not sleep the new one-second
hint), while 429 waits one second. Two expired eight-second attempts can consume
most of the twenty-second batch budget; a final in-flight request may return
202 after that budget, causing the separate final finish assertion. Committed
status does not shortcut any of these stages or eliminate custody re-validation.
The missing per-attempt data means these specific paths are not yet attributed
to each of the ten failures.

The current follow-up merges #120 into #132 so the actual combined acceptance
harness is versioned here; the #120 branch itself is unchanged. It corrects the
client model to **six producer requests on the wire, including confirmations**.
All six background threads remain alive. During the confirmation batch, one
released client slot is reserved for the confirmer, with five background slots;
existing in-flight requests are not cancelled or evicted. Before/after that batch
all six slots are available to background traffic. Slot waiting is charged to
the original twenty-second confirmation deadline. No server queue size, TLS
budget, priority exception, deadline or safety assertion is changed. This is a
test-side oversubscription correction, not a new server promise of fairness
across refused requests or support for seven concurrent producer connections.

Cheap bounded test-side records now capture each late-confirmation attempt's
send time, HTTP code, error code, retry_after_seconds, wire latency and client-slot
wait. They are kept with logging OFF and emitted under SUSTAINED_FAILURE on a
panic. Only the confirmation client records them; background traffic adds no
history formatting or history lock. The tail holds 1,024 rows with an explicit
omission count, including incomplete/unsent attempts, and never stores bodies or
credential material. Passing runs print no per-attempt lines. New helper tests
cover wire-slot limits/reservation and trace fields/bounds. The current
coordinator execution results are recorded at the top of this document.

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

## Logging-OFF recurrence capture

Use the same disposable WSL combined branch (#132 + updated #120), audited
service executable and gate SQLite flags as the failed runs. Retain OFF for the
acceptance run and capture the full failure output:

```sh
FILE_MOVER_TEST_LOGGING_LEVEL=off cargo test -p file-mover --test api sustained_sender_load::timer_retries_do_not_starve_under_sustained_sender_load -- --exact --nocapture --test-threads=1
```

This assumes the coordinator's usual fixture/executable environment is already
set; it is not a replacement for the gate setup. Preserve #117's captured
stderr and full status JSON plus the new SUSTAINED_FAILURE attempt rows.
For recurrence, repeat the twenty-run OFF acceptance. The coordinator's Debug 7/7 did not
reproduce the OFF failure; the server Debug events below remain optional
investigation tools and must not replace OFF acceptance.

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

The current suites, isolated logging-OFF twenty-run acceptance and both CI modes
pass as reported above. The additional logging-OFF contention scenario passed
10/10; its concurrent API suite had the separate ConnectionRefused failure
described above. The historical 0/20 timer-stall batch remains an open P2 risk:
it no longer reproduces at this contention level, but its cause is unattributed.
The seed phase-3 stall remains open; neither issue is declared fixed by FIFO
reordering or by test corrections. The admin action observer deadline is a
pre-existing P3.

The worker cannot execute Cargo or the real service here. Portable contract,
trace and whitespace checks are run; no worker Rust/WSL/SLES result is claimed.
