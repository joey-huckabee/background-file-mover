# PR #132: blocking loaded-progress investigation

Status: **full-suite and qualification reruns pending; do not merge**.
The coordinator reports 20/20 isolated logging-OFF runs at `31635fb`, 143/143
unit tests, clean Clippy and a green production gate. The qualification gate and
parallel-suite failures below still need reruns. Earlier failed evidence is
preserved in the historical investigation sections; it is not counted as a pass.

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
qualification failure is consistent with the absent input. Its corrected
qualification execution remains pending.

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

### Admin delete 503: existing action path; exact trigger unresolved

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

This is an existing failure mechanism and a previously reported flaky test,
not evidence of a new admission interaction. Whether this occurrence was the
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

## Confirmation admission: latest evidence and scope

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
cover wire-slot limits/reservation and trace fields/bounds; Rust execution and
unchanged OFF twenty-run acceptance still require the coordinator.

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

## Next local OFF acceptance and capture

Use the same disposable WSL combined branch (#132 + updated #120), audited
service executable and gate SQLite flags as the failed runs. Retain OFF for the
unchanged acceptance run and capture the full failure output:

```sh
FILE_MOVER_TEST_LOGGING_LEVEL=off cargo test -p file-mover --test api sustained_sender_load::timer_retries_do_not_starve_under_sustained_sender_load -- --exact --nocapture --test-threads=1
```

This assumes the coordinator's usual fixture/executable environment is already
set; it is not a replacement for the gate setup. Preserve #117's captured
stderr and full status JSON plus the new SUSTAINED_FAILURE attempt rows.
Repeat the same twenty-run OFF acceptance. The coordinator's Debug 7/7 did not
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

Attribution of each remaining failure from the new OFF attempt trace, any needed
server fix and unchanged 20/20 acceptance remain **pending**. The six-client
correction does not establish that all earlier timer/seed failures are resolved. Do not treat a scheduler-only counterexample as that reproduction.
The worker cannot execute Cargo or the real service here. Portable contract,
trace and whitespace checks are run; no local Rust/WSL/SLES result is claimed.
