# Bounded FIFO producer admission

Design requested 2026-11-28; user decisions recorded below on the same date.
**The revised design still requires review before implementation.** This
document proposes scheduling changes only; it implements nothing and does not close any release gate.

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

## Approved policy and resource budget

**User decisions, 2026-11-28:** five waiting plus one active producer request;
eight-second queue residence within the unchanged ten-second request deadline;
FIFO with a bounded Ready202 replay credit from the start; a one-second retry
hint on admission service_busy; reserved TLS capacity for admin and independent
operator capacity; removal-only replay exclusion; the fairness scope below.
Operator actions remain on the writer, unchanged.

Five waiting plus one executing matches the existing six producer connection
permits. Fixed constants, not new configuration, keep the policy small enough to
qualify. There is one bounded ticket set, not five places per lane. FIFO applies
within normal and replay classes, with at most one Ready202 replay overtaking
before each normal dispatch, as specified below. No overflow waiting tasks.

### Exact connection and TLS execution budgets

Keep **8 global connection permits**, at most **6 producer connections**, at most
**4 admin connections**, and a **7-connection combined producer/admin cap**,
leaving **1 exclusively for the private operator**. The operator is a private
Unix-socket audience on the main runtime, not TLS: it needs no TLS job slot and
must never depend on the TLS executor to accept or answer. Do not add an operator
HTTPS audience or let a producer consume its global connection reservation.

Change the TLS job budget explicitly from today's shared six request slots plus
two stream slots to **12 total queued/running TLS jobs**, partitioned:

| TLS job class | Hard limit | Who can use it |
|---|---|---|
| Producer request | 6 | Producer listener only; includes FIFO waiting and actual running work |
| Admin request/handshake | 4 | Admin listener only; producers cannot borrow these slots |
| Admin SSE stream | 2 | Existing authenticated stream transition only; neither request class can borrow these slots |

There remain **2 executor OS threads**. Bound each executor queue at **6** and
the sum of queued/running jobs at **12**, with role permits held through actual
future exit/drop. Select request class from the already separate listener before
TLS dispatch, not from unauthenticated headers. Admin takes an admin-request
permit even for its handshake. An SSE upgrade takes its dedicated stream permit
before relinquishing the admin-request permit; the total budget still applies,
and failed upgrades retain/release ownership correctly. No uncounted handoff or
nested detached TLS task is allowed. A producer can't take more than six jobs,
even if timed-out handlers or non-yielding futures have not actually exited.

Thus six queued/running producers cannot exhaust the TLS queue/job budget for
admin; four admin request slots remain protected. The operator's reserved global
slot and separate runtime provide its isolation rather than an unused fictitious
operator TLS slot. Existing four-browser/global connection limits still apply:
this is capacity isolation from producers, not a guarantee against admin-only
saturation or arbitrary CPU stalls. Two fixed TLS threads are not a CPU quota.
The role maxima sum exactly to the executor cap: **6 + 4 + 2 = 12**.
Two queues of six can hold all twelve jobs even before either reactor polls
one. Queued and running jobs share the same twelve permits, so running work
cannot be added on top of twelve queued jobs. Separate role permits prevent
producers borrowing any of the four admin slots. Connection limits can reduce
simultaneous admission further: with six live producer connections, the existing
seven-connection network cap permits only one live admin request, not four.
With capacity available under that existing cap, all four admin requests must
be supported; no new two-request restriction is introduced. Unexited producer
jobs can retain six TLS permits after their client goes away without consuming
admin's four executor permits.

No new thread or dependency is proposed. This bounded increase in retained TLS
jobs must be covered by updated executor budget/lifetime tests before enabling
producer waiting. Keep
`several_admin_connections_are_served_and_the_operator_keeps_its_slot` in
[`tls_listener/admin.rs`](../rust/crates/file-mover/tests/tls_listener/admin.rs)
**unchanged**: hold three admin connections, serve a fourth, refuse a fifth,
and serve private operator health. Preserve its existing assertion and timeouts;
do not lower the supported concurrency to fit the new partition.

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
an unprotected start is insufficient. Enqueue is not TLS policy admission.
A queued old-policy request cannot
outlive reload draining and gain authority. A source-space deferral finishes the
old attempt and must requeue at the tail with renewed lease admission; it cannot
keep its position or bypass the FIFO on the second attempt.

## Bounded replay credit and custody exclusion

**Approved: at most one completed-job Ready202 replay may go ahead of each
normal claim.** Use the same five-entry bounded ticket set with two logical
classes. New and unfinished requests, including unknown classification, are
normal. Each class preserves enqueue-ticket order. A global credit starts at
one; if both classes are waiting, dispatch the oldest replay only when credit
is available, spending it. Once spent, the next eligible normal request must
run before another replay may overtake it. Each normal dispatch replenishes
exactly one credit; credits never accumulate. If only one class is waiting,
serve it in FIFO order without inventing work. Serving replays while no normal
waits does not replenish credit. Expiry/cancellation does not replenish credit;
a normal dispatch does. Timer passes occur after either class as below.
A newly arriving replay can therefore overtake a waiting normal request only
within that one-credit rule; a flood cannot postpone the oldest normal dispatch
through repeated credit resets. No credit is granted per client or per replay.

Classification is a bounded **writer-side hint**, never a ReadStore query or a
202 authorization. After an authenticated, structurally valid request obtains a
ticket, asynchronously submit one narrow lookup to the existing writer. It may
mark the queued ticket replay-eligible only for a still-tracked, exactly matching
request whose authoritative handoff is Ready202. No separate classification
queue, thread or unbounded Store caller is allowed. A fixed five-permit
classification budget covers queued/running lookups through actual writer
completion, not just ticket lifetime. Expiring a ticket cannot free a lookup
permit early. Use bounded nonblocking writer enqueue and existing oneshot replies;
no detached waiter tasks. A ticket without a lookup permit stays normal. Do not call synchronous `Store::call` on a TLS executor or the
reactor. Busy/error/no reply leaves the ticket normal, with unchanged expiry.
The consumer does not wait for classification and no lookup extends a deadline.

A hint updates class under the ticket lock only while Queued. A late result
cannot revive a retired ticket, change its enqueue sequence, or affect Started
work. Within the replay class choose the lowest enqueue ticket currently marked
eligible. No precheck result is exposed to the caller; execution repeats exact
immutable comparison, source scope, custody and all contract-order checks on
the writer/claim path. A job cleared or changed after classification receives
its current authoritative result. No request coalescing or cached receipt is
introduced. This small writer lookup is the only extra pre-execution Store work;
measure its effect on writer load and preserve query-side separation.

### Measured-cost wait estimates, not guarantees

Using the reviewer's WSL observations: a one-file new claim costs about
5 × 0.15 = **0.75 s**, a one-file Ready202 replay about **0.15 s**, and a full due
timer pass 16 × 0.15 = **2.4 s**. Ignore Store/dispatch overhead for this estimate.

- **Without credit:** five new requests ahead, each followed by a due pass,
  imply 5 × (0.75 + 2.4) = **15.75 s (about 16 s)**. This exceeds the eight-second
  queue bound and explains why FIFO alone need not help a re-ask.
- **With credit, oldest eligible replay, credit available:** wait for at most
  the active one-file normal request and its pass: **3.15 s** before dispatch.
  If credit was already spent by an active replay, then a due pass, one mandatory
  normal and its pass may intervene: 0.15 + 2.4 + 0.75 + 2.4 = **5.7 s**.
- **With older replay backlog:** each older replay plus mandatory normal/pass
  pair can cost another **5.7 s**. With four older replays and an active normal,
  a last replay can wait about 3.15 + 4 × 5.7 = **25.95 s**, allowing replacement
  normals to arrive. Such a ticket expires at eight seconds instead. Credit
  improves the first waiting replay, not all six recorders unconditionally.
- **Normal-request cost of priority:** a later one-file replay plus its due pass
  can add **2.55 s** per normal dispatch opportunity. A conservative five-normal
  predecessor estimate can grow from 15.75 s to **28.5 s**, assuming a fresh
  replay is available for each credit. Eight-second expiry still applies.

These are bounded-work cost scenarios, not strict worst-case wall-clock bounds:
256-file jobs, slow storage, Store delay and scheduler stalls cost more. The
credit prevents unlimited replay overtaking of normal work, but neither class
has a guaranteed successful 202 before expiry. Retain the 20-second realistic
confirmation acceptance test; if it fails, bring evidence back for design review,
not more priority or a larger timeout hidden in implementation.

Retain `process`, authoritative replay comparison and
[`validate_handoff` / `validate_existing`](../rust/crates/file-mover/src/claim_worker.rs).
Never reopen reused original names to validate a handed-off job. Respect the
recorded release of custody by confirmed deletion or move-mode cleanup.

**Same-job exclusion is against source removal/deletion only. Do not reuse
`ActiveJobs::enter`: normal delivery holds that token for its whole duration.**
A recorder whose 202 was lost must still get a fully validated 202 while its
potentially long delivery is reading the retained source.

Introduce a separate bounded, per-job removal gate shared by replay validation
and *all* source-removal paths (confirmed retained deletion, move-mode source
cleanup in either worker route). A replay takes a shared validation lease;
removal takes an exclusive lease. Normal delivery reads take neither removal
lease nor an exclusive replay-blocking token. Use short in-memory synchronization
and nonblocking acquisition, no mutex held across child I/O. Keep entries only
while leases/reservations exist, with owner counts bounded by actual active
claim/removal workers; no permanent map of historical job IDs.

Acquire the appropriate lease before the first fresh writer authorization check
for the effect, and retain it through actual child exit and receipt/result
persistence. No read-check-then-acquire gap. Exclusive removal cannot begin while
validation runs, and replay cannot enter a removal interval. On replay contention
return retryable `503 handoff_pending`, never a cached 202 or recording_blocked;
removal contention defers its existing worker iteration without marking a failed
deletion. No thread waits for a lease while holding the claim lane. Retain
ActiveJobs for its existing delivery/clear/cancellation purposes; this separate
gate does not replace it or change operator command serialization.

After acquiring the removal/validation lease, re-read authoritative job/custody
state on the writer. Honor custody already given up by deletion or cleanup;
never reopen reused original names. Keep global `claim_active`, history-clear,
cancellation and fresh cleanup eligibility checks. All file/SQLite checks remain;
never hold a SQLite transaction around child I/O. Clear must not race active
replay validation; use its existing claim-active exclusion. Release leases on
all paths after actual child exit, including stop, error and lost replies.
Integration must test every source-removal path and both replay/removal orderings;
no successful replay during ordinary delivery may be gated on delivery finishing.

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

- An eligible queued request cannot be overtaken within its class; the only
  cross-class exception is one Ready202 replay credit per normal dispatch.
  At enqueue at most five older producer requests (including active work) exist;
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
finite operation times and an unexpired place, later same-class arrivals cannot
displace it, and replay overtaking is credit-limited;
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
`service_busy` gets the approved one-second hint. The design, contract and
structural fixtures record this approved target; runtime support is still
pending. Keep the quickstart describing shipped behavior until implementation
adds the hint, then update its timing guidance and busy row in the same PR. The
existing contract allows integer delays for controlled 503s; no new error code
or weaker source-release meaning is introduced. Add runtime header/body agreement
checks during implementation; schema fixtures alone do not prove HTTP behavior.

`handoff_pending` remains necessary: an already Started request can exceed the
original ten-second reply deadline; an unknown child/RPC receipt, changed payload
observation, incomplete handoff or same-job custody contention can also produce
it. The scheduler only reclassifies a **known unstarted** expiry as `service_busy`; it does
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
| FIFO / replay credit | Control enqueue and classification order. Assert FIFO per class, at most one replay overtakes before each normal dispatch, no accumulated/reset credits on expiry, and normal progress under a replay flood. Exercise late classification and full queues; stale hints never authorize 202. |
| Bound / full | Exactly five waiting entries plus one executing; the next enqueue refuses immediately with service_busy, delay 1 in JSON and header. Cancellation/expiry reclaims capacity. No overflow waiters. |
| Timeout / dequeue race | Advance the clock past eight seconds while A is held. Expired work replies busy without Store acceptance or child effects, even when A later exits. Exercise both sides of the Queued→Started race; only Started may continue after caller timeout. |
| Disconnect / cancellation | Drop a handler before dequeue, observe ticket retirement and no job; drop after Started, release the child and verify one durable outcome and same-ID replay. Test unobserved-close semantics without assuming rollback. |
| Stop / reload | Queue several tickets, stop, and prove all unstarted usable replies are service_stopping and no effects start. Revoke a queued TLS lease and prove no stale admission; retain guard until actual active child exit. |
| Timer alternation | With both sources continuously ready, observe one producer then at most one due pass; every pass uses at most 16 child ops. Include full queue, expired entries and immediate retry continuation. |
| Replay / removal | Qualification barriers exercise replay-first and every deletion/cleanup-first path. Assert no overlap of validation and removal child operations, no false blocked result, and correct replay after custody release; preserve reused originals. Clear cannot win while replay is claim-active. Pause ordinary delivery and require a full replay 202 before releasing delivery. |
| Reserved TLS capacity | Fill producer FIFO over native HTTPS; admin sign-in and authenticated detail still succeed, and private operator health/status answers. Keep the existing four-admin concurrency test unchanged. Assert role limits 6/4/2, total TLS jobs 12, queue limits 6 each, and global/operator reservation under stuck producer jobs and SSE upgrades. No producer borrows admin capacity. |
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

## Rollout and decision status

The decisions at the top are **approved 2026-11-28**, including bounded replay
credit from the first implementation, the retry hint, removal-only exclusion and
the stated fairness scope. The exact TLS partition above is the design resolution
of the approved reservation requirement, subject to review of this revision.
No code is authorized by treating unreviewed implementation details as settled.

1. After review and #117/#120 integration, add the bounded FIFO/credit state
   machine and deterministic tests. Add bounded writer classification without
   moving authorization or operator actions to the query side.
2. Implement reserved TLS class budgets **before enabling producer waiting**.
   Wire handlers, lifecycle/lease cancellation and timer alternation. Add the
   separate removal gate and all delivery/replay/removal regressions.
3. Implement controlled-503 retry hints with runtime header/body tests. The
   contract/structural fixtures in this docs PR describe the approved target,
   not shipped support. Update the quickstart and operator instructions together
   with the runtime behavior, and record full acceptance
   results before merge. No switch retaining a second instant-refusal path.

No new dependencies are proposed; std collections/synchronization and already
pinned Tokio facilities suffice. If implementation requires a new crate, feature,
protocol deadline or producer continuation mechanism, return it as a separate
user question. Do not treat this document as that authorization.

## Source review and limits

Read the current claim dispatch/consumer, process/replay gates, handoff custody
validation, deletion/cleanup ActiveJobs usage, TLS handshake watch and reload
lease admission, missing-retry scheduling, producer contract/quickstart and the
analysis/increment evidence cited above. Local document checks cover links,
trace consistency and whitespace only. No runtime code, Rust build, real-service run,
SLES gate, installation or operational state was changed or exercised here.
