# Bounded FIFO producer admission

Design draft, requested 2026-11-28. **Review and user approval are required
before implementation.** This document proposes scheduling changes only; it
implements nothing and does not close any release gate.

## Scope and evidence

Producer requests currently use a one-slot `sync_channel::<Work>(1)` and
`try_send` in [`submission_reply`](../rust/crates/file-mover/src/lib.rs).
A full slot returns immediate `503 service_busy`. Six producer connections
compete for that slot; there is no ordering promise for refused callers.
The coordinator reports that a completed-job confirmation could not obtain its
202 within 20 seconds in 11 of 20 PR #120 runs. See
[load failure analysis](LOAD-FAILURE-ANALYSIS.md),
[test flake analysis](TEST-FLAKE-ANALYSIS.md), and increments
[171](RUST-INCREMENT-171.md) and [173](RUST-INCREMENT-173.md).

A replay is not a cached HTTP receipt: contract
[step 4](api/PRODUCER-MANIFEST-CONTRACT.md#identity-replay-and-admission-ordering)
requires authoritative immutable-request comparison and custody validation.
A new claim costs roughly five supervised exchanges per file; the coordinator
measured about 0.15 seconds per exchange on WSL. These are host observations,
not service-time guarantees. Missing-file retries run on the same claim thread.

**Recorded user decision, 2026-11-28 (item #2):** cancel, retry, resume,
reset-missing, clear and delete stay serialized on the writer. Neither these
commands nor any read authorizing effects moves to ReadStore. Query-side results
may only be displayed. The [read-pool boundary](DATABASE-READ-POOL-DESIGN.md)
and display reply shapes remain unchanged.

## Recommended policy and resource budget

Use **one FIFO, no replay priority**, with **five waiting entries and one active
producer request**. Fixed constants, not new configuration, keep the policy
small enough to qualify. Five waiting plus one executing matches the existing
six producer connection permits; increasing the queue beyond this would mostly
retain work after callers have gone away. The global eight connection permits,
operator reservation, admin limits and two TLS executor threads remain unchanged.
No new connection, worker thread or unbounded waiting task is created.

A request enters only after existing framing, authorization, body validation,
header/body binding and configured source-scope checks. An entry contains the
bounded parsed submission, acceptance context, reply sender, monotonic ticket,
expiry, cancellation state and existing TLS lease where applicable. Existing
64 KiB body and 256-file bounds remain. Admission owns at most six such requests;
there is no second overflow queue or unlimited semaphore-waiter list. This bounds
retained request objects, not the whole process's memory or SQLite response sizes.
A still-running request whose caller timed out continues to occupy the active
slot until actual processing exits; new connections cannot create extra workers.

**Queue residence: at most eight seconds**, measured from successful enqueue
using a monotonic clock. Keep today's ten-second `submission_reply` deadline,
including a source-space probe and any second attempt. Each attempt uses the
lesser of enqueue+8 seconds and the original request deadline; a capacity probe
never resets the original deadline. An early dequeue does not grant a fresh ten
seconds. Eight seconds leaves a nominal two seconds for processing in the common
case; it does not guarantee that processing can finish in two seconds.

The existing five-second HTTP framing/read deadline and five-second TLS
handshake/executor-acceptance deadline remain unchanged. The TLS handshake watch
is disarmed after handshake completion, before `connection` processes the HTTP
request: the proposed eight-second **claim** queue does not extend that watch or
borrow its budget. Queue waiting is an async future on the existing handler;
never block a Tokio executor on an mpsc send, condition variable or Store call.

A short mutex protects a `VecDeque` and ticket/state transitions. Only bounded
in-memory operations run under it; never hold it over a Store call, await,
certificate validation, payload operation or reply write. Use existing Tokio
notification/oneshot facilities for wakeups and async deadlines, and the claim
thread's bounded timed wait for work. No new dependency or feature is needed.

## Enqueue, timeout and disconnect semantics

Tickets are assigned under the queue lock at successful enqueue. That is
**arrival order**, not TCP accept order, first byte arrival, recorder identity,
or time spent parsing a slow request. At most one request per connection enters
this queue; the server already closes the response connection. Full queues
return `503 service_busy` immediately, without Store access or payload effects.

Each ticket moves once from Queued to either Started or Retired. A timeout or
cancel races dequeue under the same lock. Expired entries are removed promptly
by the handler's deadline wakeup, and checked again by the claim thread before
starting. Entries retired before Started cannot call `process`, accept a job or
claim a file later. No expired entry survives as hidden work in the old mpsc
channel. Store nothing durably just to reserve a FIFO position.

At queue expiry, return `503 service_busy`, `retryable:true`, with
`source_paths_released:false`. Return JSON `retry_after_seconds:1` and matching
`Retry-After: 1` for these admission-busy responses, including queue-full
refusals. This is a suggested retry delay, **not a reservation or a prediction
that storage will recover in a second**. A slow or blocked child has no known
completion time. Do not add that hint to unrelated 503s without a reason.

Cancellation of the connection handler drops a queue-registration guard. It
retires an unstarted ticket and releases its queue slot and lease references.
An observed disconnect or TLS revocation uses the same path. A physical peer
close is not necessarily observed while waiting for a reply, particularly over
TLS: do not promise immediate disconnect detection or add a competing TLS reader.
An unobserved disconnect can still reach Started before expiry. Such work obeys
today's lost-reply rules. Once Started wins the race, cancellation drops only the
reply destination; processing and custody continue through actual child exit.
Neither socket close nor a timeout proves rollback, file restoration or no job.

At dequeue, check stop, cancellation, expiry and the existing TLS lease admission
again before Store admission or effects. Keep certificate expiry/chain/generator,
policy generation and `Lifecycle::while_running` admission checks on the effect
path. Final start authorization must use the lifecycle admission barrier for
all transports, including HTTP/UDS with no TLS lease; a stop-check followed by
an unprotected start is insufficient. Enqueue is not TLS policy admission. A queued old-policy request cannot
outlive reload draining and gain authority. A source-space deferral finishes the
old attempt and must requeue at the tail with renewed lease admission; it cannot
keep its position or bypass the FIFO on the second attempt.

## Replay priority and custody exclusion

Recommendation: **no priority lane and no speculative Store lookup before
queueing**. Ready202 replays join the same FIFO as new and unfinished requests.
One file's replay is often cheaper than a new claim, but a 256-file replay still
needs many supervised validations. Giving all Ready202 jobs priority would let
frequent confirmation traffic starve new files. Separate lanes need weighted
scheduling, classification races and another saturation policy. FIFO removes
overtaking without either complication.

A ReadStore lookup must never authorize a 202 or choose a path that skips
validation. A future priority experiment could use a bounded writer lookup only
as a hint, followed by full authoritative checks on execution. It is unnecessary
for this proposal and would add writer traffic before admission. Even a writer
Ready202 lookup is not itself sufficient custody proof. No request coalescing,
shared reply cache, UUID deduplication queue or special completed-job fast path
is proposed. Conflicting requests still get the existing conflict result in the
contract's order, once executed.

Retain `process`, authoritative replay comparison and
[`validate_handoff` / `validate_existing`](../rust/crates/file-mover/src/claim_worker.rs).
Never reopen reused original names to validate a handed-off job. Respect the
recorded release of custody by confirmed deletion or move-mode cleanup.

**Same-job exclusion is an implementation requirement, not an assumed property
of FIFO.** Cleanup and deletion run on delivery threads today. The existing
validator rechecks `retained_copy_released` when removal races a child failure;
claim-thread serialization alone does not exclude those other threads.
Before replay custody child operations, acquire the shared per-job
`ActiveJobs::enter` token already used by deletion/cleanup. Perform fresh writer
checks after acquiring it. If another owner holds it, return retryable
`503 handoff_pending`; do not wait holding the claim thread or manufacture a 202.
Hold the token and instance ownership through the last real child exit and
required receipt checks. Release it on all error paths. Do not hold a SQLite
transaction open around child I/O. If a token covers normal delivery as well,
that can transiently defer replay; do not bypass it to improve measurements.

Operator scheduling/authorization remains on the writer; this token only
excludes overlapping same-job effects. Keep history-clear and cancellation
checks, the existing global `claim_active` signal, and fresh cleanup eligibility
checks after token acquisition. No clear/reconstruction or stale receipt may
revive forgotten ownership. Integration must test both orderings of replay
versus removal; it must not silently weaken this exclusion if adapting the
existing token needs more work.

## Timer scheduling and the precise fairness promise

The claim thread owns the FIFO consumer and missing-retry scheduler. Keep the
current rule: after one producer request, run **at most one due retry pass**, then
consider the next live FIFO entry. With no producers, continue due passes using
the existing timed wait. A pass retains its **16 child-operation budget**,
round-robin job cursor and immediate continuation when its budget runs out.
Never drain the entire producer queue before checking timers, and never drain
all due timer work before servicing a waiting producer. An expired/cancelled
producer is not an excuse to skip a due pass indefinitely.

Scheduling promises:

- An eligible queued request cannot be overtaken by a later producer ticket.
  At most five older producer requests (including active work) can precede it;
  at most one due timer pass intervenes between consecutive producer requests.
- Every queued request reaches Started or a terminal pre-start response within
  eight seconds of enqueue, subject to runtime scheduling. Its timeout wakeup
  must not depend on an idle claim thread. Stop/revocation can end it earlier.
- Timer work gets a scheduling opportunity after each producer execution;
  producers get an opportunity after each due pass. Neither source has strict
  priority over the other. This is no-starvation **at scheduling boundaries**.

This is not an unconditional promise of a 202 in eight/ten/twenty seconds, nor
per-recorder bandwidth fairness. A full queue still refuses new arrivals, and a
caller repeatedly arriving only when full has no persistent place across retries.
A valid request can time out before execution if preceding work is slow. With
finite operation times and an unexpired place, later arrivals cannot displace it;
with blocked I/O no successful-admission wall-clock bound is possible.

Producer processing currently runs a whole job between timer passes. This
proposal does not introduce preemption inside Observe/Allocate/Apply or resume
arbitrary producer calls mid-transaction. Therefore the increment 171 ten-second
no-new-late-claim assertion remains a **measured fixture acceptance criterion**,
not a universal production deadline for 256-file requests. Increment 163's
budgeted timer opportunities and increment 171's late-file progress must remain
intact in their tested workloads. If fair FIFO alone fails that progress test
because one producer operation is too long, stop and bring a bounded producer
continuation/quantum design to review; do not enlarge the bound to force a pass.

## Replies, contract and shutdown

No new status/error codes or error-envelope fields. The existing
[producer retry table](PRODUCER-QUICKSTART.md#4-retry-timing) still applies:
usable JSON delay, then a valid Retry-After, then 5/10/20/30-second fallback;
`retryable:false` always stops automatic retries. Queue-full/queue-expired
`service_busy` gets the proposed one-second hint. Implementation must update the
quickstart's statement that only 429 supplies a delay and add controlled-503
fixtures/checker coverage. The existing contract allows integer delays for
controlled 503s; approval is requested for this policy, not a new error code or
weaker source-release meaning.

`handoff_pending` remains necessary: an already Started request can exceed the
original ten-second reply deadline; an unknown child/RPC receipt, changed payload
observation, incomplete handoff or same-job custody contention can also produce
it. FIFO only reclassifies a **known unstarted** expiry as `service_busy`; it does
not turn uncertainty into absence, a permanent block, or success. A deadline
racing Started returns pending if processing won, even if effects have not yet
been observed by the handler. Status reads remain on ReadStore and do not
retroactively authorize a receipt. A producer always retries the same UUID/body
and releases source paths only on a valid whole-set 202.

On stop, call the existing lifecycle stop admission barrier first, close enqueue,
and drain queued tickets with `503 service_stopping` when their transport is
usable. No queued request starts after that barrier. A disconnected/revoked
transport need not receive JSON. Started processing, supervised children and
already admitted transfers follow today's shutdown/custody rules; preserve the
first deadline and retain guard/permits until actual exit. Dropping FIFO ownership
must wake every pending handler, not strand an oneshot or detach a child.

## Tests and acceptance before merge

Use deterministic scheduler tests with injected monotonic times and barrier-driven
workers; do not infer FIFO from sleeps or scheduler luck. Add module tests beside
the new admission implementation, plus real-service regressions in
[`tests/api.rs`](../rust/crates/file-mover/tests/api.rs).

| Case | Required evidence |
|---|---|
| FIFO / no priority | Hold active A, enqueue B–F in controlled order, include Ready202 and new jobs, then release. Start tickets in exact enqueue order; later replays cannot overtake new jobs. |
| Bound / full | Exactly five waiting entries plus one executing; the next enqueue refuses immediately with service_busy, delay 1 in JSON and header. Cancellation/expiry reclaims capacity. No overflow waiters. |
| Timeout / dequeue race | Advance the clock past eight seconds while A is held. Expired work replies busy without Store acceptance or child effects, even when A later exits. Exercise both sides of the Queued→Started race; only Started may continue after caller timeout. |
| Disconnect / cancellation | Drop a handler before dequeue, observe ticket retirement and no job; drop after Started, release the child and verify one durable outcome and same-ID replay. Test unobserved-close semantics without assuming rollback. |
| Stop / reload | Queue several tickets, stop, and prove all unstarted usable replies are service_stopping and no effects start. Revoke a queued TLS lease and prove no stale admission; retain guard until actual active child exit. |
| Timer alternation | With both sources continuously ready, observe one producer then at most one due pass; every pass uses at most 16 child ops. Include full queue, expired entries and immediate retry continuation. |
| Replay / removal | Qualification barriers exercise replay-first and deletion/cleanup-first. Assert no same-job custody child overlap, no false blocked result, and correct replay after recorded custody release; preserve reused original names. Clear cannot win while replay holds the active token. |
| Deferral | Source-space re-probe requeues at the tail with the original end-to-end deadline and fresh TLS admission. It cannot overtake a waiting ticket. |
| Contract | Exact five-field errors, matching Retry-After/JSON delay, unchanged conflict/cancellation/size precedence and 202 custody proof. Cover native HTTPS, protected UDS and loopback test transport. |

**Integration prerequisites:** #117 diagnostics and #120's realistic producer
retry behavior should merge **before** implementation acceptance. Both PRs remain
open at this document's source inspection. Rebase on their eventual merged
versions, preserving continuous bounded stderr capture, bad recording/job
identification and panic diagnostics. Do not fold unreviewed harness changes
into the admission implementation to disguise a failure.

Run the #120 scenario **20 of 20 consecutively** on the coordinator's ordinary
WSL debug host with gate SQLite flags, logging OFF, default six paced senders.
Use its 20–100 ms bounded retry pauses/jitter as compressed producer retry timing,
count `service_busy`, `handoff_pending` and `rate_limited` separately, retain all
attempted UUIDs, and give late confirmations their own guaranteed grace while
senders stay running. Include repeated zero-sender baselines for comparison.
Keep all safety assertions: no `recording_blocked` for valid fixture files, no
unexpected errors, exact job counts/IDs, unchanged replay receipts, every job
Committed before stop, no delivery failure, health responsiveness and the
ten-second no-progress late-file check. Every late job must reach whole-set
handoff and obtain its 202 during the sender window/grace. A result that only
counts timeout responses as fair does not pass this real-service criterion.

Record arrival/start/expiry times and queue high-water, throughput, each refusal
count, late-claim time and status p50/p95/p99/max. Run a focused six-recorder
confirmation case with other traffic continuously active: every completed-job
re-ask must obtain 202 within its stated 20-second fixture budget with paced
retries. Keep exact tests for multi-file replay and large new jobs; document
where the ten-second processing deadline legitimately returns pending. A
persistent failure is evidence to revise this design (for example, producer
quanta), not to skip custody checks or silently introduce priority.

Use #128's ordinary status poller concurrently. Require zero
`storage_unavailable` and zero `service_busy` in ordinary display polling. Compare
its latency distribution against the [increment 173](RUST-INCREMENT-173.md) AFTER
baseline on the same host, alternating old/new runs; investigate a systematic
p95/p99 increase rather than claim identical latency from one sample. No new
display work may pass through the claim queue or writer. Deliberately saturating
the read pool may still return service_busy in its separate test.

The coordinator runs fmt, Clippy, relevant unit/API/TLS/admin suites, repeated
load and confirmation runs, and both SLES CI gate modes. Independent review is
required. No new NFS, production or release qualification is implied by WSL
measurements. Long I/O, CPU starvation and full-suite host contention remain
explicit limits, not refusal or success evidence.

## Proposed rollout and decisions requested

1. After approval and #117/#120 integration, add the bounded FIFO state machine
   and deterministic tests, keeping the scheduler isolated from Store semantics.
2. Wire producer handlers and the sole claim consumer, lifecycle/lease
   cancellation and timer alternation. Add same-job replay exclusion and its
   deterministic removal regressions. Keep operator actions on the writer.
   Treat these invariants as necessary before enabling the new path.
3. Add controlled-503 retry-hint fixtures/checker coverage and update the producer
   quickstart/operator instructions. Run the full acceptance matrix and record
   results in a new increment before merge. No feature switch retaining a
   second instant-refusal path is proposed.

Approval questions (recommendations above are proposals, not recorded answers):

- Approve fixed five waiting plus one active, eight-second queue residence,
  unchanged ten-second request deadline, and one FIFO without replay priority?
- Approve one-second retry hints for known admission service_busy, with the
  quickstart/contract fixtures updated and all uncertainty still pending?
- Accept the stated scope of fairness: no overtaking within accepted FIFO work,
  bounded terminal queue outcomes and alternating timer opportunities; no
  unconditional per-recorder success bound across retries or stalled I/O?
- Approve shared per-job replay/removal exclusion, with retryable deferral when
  its token is busy, while operator commands remain on the writer?

No new dependencies are proposed; std collections/synchronization and already
pinned Tokio facilities suffice. If implementation requires a new crate, feature,
protocol deadline or producer continuation mechanism, return it as a separate
user question. Do not treat this document as that authorization.

## Source review and limits

Read the current claim dispatch/consumer, process/replay gates, handoff custody
validation, deletion/cleanup ActiveJobs usage, TLS handshake watch and reload
lease admission, missing-retry scheduling, producer contract/quickstart and the
analysis/increment evidence cited above. Local document checks cover links,
trace consistency and whitespace only. No code, Rust build, real-service run,
SLES gate, installation or operational state was changed or exercised here.
