# Large-history confirmation 503 investigation

Status, 2026-12-10: the retry-discovery product cause is fixed by **#142**,
merged in main **efc1ab2** and merged normally into #141. Strict large-history
manager acceptance now **passes on all four pinned manager/profile runs**,
with PARTIAL status for the remaining watchdog-abort and TLS/admin coverage
gaps. The exact heads, run IDs and limits are recorded below.
The investigation below preserves the earlier observations and hypotheses;
the proposed retry-discovery fix is now delivered, not awaiting implementation.

## Resolution and measured results

The writer reconstructed every claim-bearing job before excluding completed
handoffs, then rescheduled discovery from pass start. #142 filters settled
history with the authoritative reservation ledger, yields between bounded
32-header pages, schedules idle discovery from pass end, removes redundant
writer queue turns, and checks per-job due time at dispatch. No authorizing
read moves to ReadStore. See [the implementation and evidence](RETRY-DISCOVERY.md).

At reviewed code **8fd63a9c**, the coordinator reported all GitHub SLES gates
passing, logging-OFF sustained load **5/5**, mover-store **129**, file-mover
library **165**, full API **158/158**, and clean clippy. The reviewer approved
with no correctness issues.

For 10,000 settled jobs / 2,560,000 files (WSL, gate SQLite flags), release
discovery / queued scope / queued accept improved from **24.9 s / 24.9 s /
25.1 s** to **0.58 s / 1.6 ms / 93 ms**; optimized typed loads were **0**.
Debug optimized results were **1.28 s / 4.0 ms / 83 ms**, also zero typed loads.
These store-only measurements explain the original writer deadline exposure;
they do not substitute for the real-manager acceptance now recorded below.

#141 retains the exact strict confirmation/display/clear assertions, the
1,200 s startup bound, /proc sampling and measurement-only availability probe.
A diagnostic recovery after the first 503 still cannot turn a failed case into
a pass. No harness behavior changed in this merge/update.

## First post-#142 manager rerun: harness body correction

228 debug `systemd-20261210T102152Z-109e64a2` at #141 20c1f8e3 used passing
gates `20261210T095231Z-702b2308` (production) and
`20261210T090343Z-9069bd12-nfs-qualification`. It again passed 12/14 cases,
but both history cases now passed login and confirmation. The first clear POST
(sequence 3, jobs 1–32) returned 400 `invalid_selection` in about 0.9 s. Cleanup
was clean. One large-state startup reported preflight 84.190148 s, writer full
validation 60.880908 s and reader open 0.020089 s.

This is a confirmed **harness request-shape defect**, distinct from the fixed
writer starvation. `admin.rs::clear_history` calls `retry_context::selection`,
which strictly deserializes `JobSelection.job_ids` as `Vec<i64>` (JSON integers),
before checking the confirmation proof. Existing admin TLS tests send
`{"job_ids":[1]}`. The harness incorrectly converted each selected ID to a JSON
string. It now sends integers, preserving their exact order and the same signed
confirmation/header. A regression exercises the helper actually used by the
POST, including a 32-ID batch, final singleton, duplicate IDs and maximum i64.
No product code, contract, deadline, failure assertion, display poll or
measurement-only probe changed. The original Rust gates are reusable; the next
228 debug manager run was pending at that point; the passing rerun is recorded
below. #143's simultaneous work was untouched.

## Original investigation (historical)

The coordinator's 228 debug run `systemd-20261208T152946Z-e8d19949` passed 12/14
cases and failed both large-history cases at the clear-history confirmation GET.
It used passing gates `20261208T141234Z-9c45a0dd` and
`20261208T144250Z-697d5adc-nfs-qualification`. Startup succeeded: one measured
instance reported daemon preflight 87.4 s, writer full validation 63.2 s and
startup validation/readers 163.4 s. Dataset construction took 57 s; database
copies took 0.7/8.2 s. The failure was around 328 s into the case. Those numbers
are coordinator measurements, not an isolated measurement of the failing query.
Cleanup was clean. No service error lines were reported.

## What the code establishes

- The harness selects **32 IDs per request**, in 313 batches, followed by a
  singleton confirmation. It does not request a 10,000-ID confirmation page.
  Even the longest request target is below 256 bytes.
- `admin.rs::confirmation_query` accepts 1–256 IDs. Invalid selections return
  400; the observed 503 is not that validation result. This is confirmation
  mode of the list route, not paginated display mode.
- `admin.rs::confirmation` calls `instance_scope`, which dispatches
  `Observation::RetryScope` through the existing observation thread and writer.
  Clear-history confirmation does not load the selected jobs. Its scope needs
  `Store::instance_id` and `Store::job_id_high_water`, small metadata queries.
  It does **not** use ReadStore. Authorizing scope reads must stay on the writer.
- `lib.rs::operator_reply` returns `service_busy` if the bounded observer queue
  refuses the request, or `storage_unavailable` if the response does not arrive
  within 2 s. `retry_scope_response` also maps store errors to
  `storage_unavailable`. Thus that code alone cannot distinguish writer queueing
  from an underlying SQLite error; absence of stderr errors does not rule out
  either. The independent display poll does use ReadStore.

## Product-side hypothesis requiring measurement

`mover-store/src/missing_retry.rs::missing_retry_jobs` performs one writer-owner
command: select every job with a missing or claim row, then fully `load` each job
before filtering `Handoff::Ready202`. This fixture has 10,000 settled, fully
claimed jobs / 2,560,000 files, so discovery loads the entire history even though
it should return no retry work. `file-mover/src/missing_retry.rs::Retry::pass`
invokes discovery on a 2 s schedule. The 16-child-operation pass budget does not
bound this store command. It can monopolize the writer while a metadata scope
request waits. Repeated discovery can also compete with clear batches.

This unbounded command is a product scalability concern on main, independent
of the startup optimization. It is a plausible cause, **not yet a measured
attribution of this 503**. Startup's 63.2 s validation is a different operation;
it must not be presented as the discovery duration. An already executing clear
transaction or another writer command can also delay scope requests.

A possible separately approved fix is authoritative SQL candidate filtering
before typed reconstruction, and/or bounded discovery pages that yield the
writer between pages. It must preserve incomplete/uncertain claim recovery and
cancellation semantics. Moving scope authorization to ReadStore, extending the
2 s public deadline, silently retrying the failing acceptance request or reducing
the fixture would conceal the limitation rather than measure it.

## Next capture

The harness now checkpoints each login/confirmation/clear attempt: fixed
operation, sequence, selection count and first/last numeric IDs, target byte
count, HTTP status, elapsed time and an allowlisted public error code. It never
records the response body, cookie, CSRF or confirmation token. Unknown error
strings become a fixed sentinel. Display failures also expose only an
allowlisted code. Transport failures record their exception class and elapsed
time. The first action failure takes one bounded, read-only `/proc` sample of
the original main PID (stat/wchan/kernel stack/io; no environ/cmdline).

Rerun 228 debug first with the same gates and logging unchanged. Inspect
`history_admin_requests` and `history_admin_failure_proc`. A near-2 s
`storage_unavailable` supports deadline queueing; immediate `service_busy`
identifies admission refusal. Neither alone identifies the monopolizing command.
Timing includes TLS/Podman overhead, not isolated SQLite execution. A separate
Store-level benchmark of `missing_retry_jobs` on this exact settled fixture,
with a scope request queued behind it, would measure that hypothesis directly
if the next capture supports it. No Rust instrumentation or product behavior
was changed in this diagnostic update. The 1,200 s startup bound is unchanged.

## Confirmed availability finding and measurement plan (2026-12-08)

The rerun `systemd-20261208T162249Z-df66c260` again passed 12/14, with both
large-history cases failing the **first** confirmation. Login succeeded in
1.64 s; confirmation selected jobs 1–32 (142-byte target) and returned
`503 storage_unavailable` after 2.875 s including transport. The main thread
was in epoll_wait; `mover-sqlite` TID 10385 was runnable, wchan 0, with about
73 s cumulative user CPU and 5.3 GB rchar. Startup preflight was 85.5 s and
writer validation 61.8 s. CPU and rchar include earlier validation: they are
**not** a measurement of one retry pass. Admin writer-side availability after
large-history restart is a confirmed product finding. The exact monopolizing
command and its individual duration are not yet runtime-attributed.

### Work scheduled around READY (main a7589ed)

Workers start before READY; their first commands can already be running when
READY is sent. These are ongoing loops, not another startup-validation phase.

| Dispatch / writer operation | Code location | Frequency and fixture behavior |
| --- | --- | --- |
| Claim timer dispatch | `file-mover/src/lib.rs:974-1004` | A new `Retry` has no discovery time, so the first pass is immediately due; due passes alternate with producer opportunities. |
| Retry discovery scheduling | `file-mover/src/missing_retry.rs:127-148`, `:194-218` | Every pass sets `discovered = Some(now)` **before** its store call. Discovery interval is 2 s, measured from pass start, not completion. A pass lasting over 2 s is already due again on return; the idle queue wait has only a 10 ms floor. Discovery also runs on passes triggered by a due retry job. |
| Entire-history retry reconstruction | `mover-store/src/missing_retry.rs:30-47` | One owner-thread closure selects the UNION of missing/claim job IDs and loads every job before filtering Ready202. It visits all 10,000 fixture jobs and reconstructs all 2,560,000 files/claims, then returns an empty retry list. This repeats without a restart or producer request. The 16-child-operation budget is applied afterward and cannot bound this work. |
| Typed reconstruction inside that closure | `mover-store/src/lib.rs:1465-1608` | Loads file rows, validates context and UUID request digest, reconstructs recording/claim state and transfer/manifest state. `mover-core/src/lib.rs:255-261` computes Ready202 from all files being beyond Pending. All fixture claims are done, so all jobs are excluded **after** reconstruction. |
| Delivery housekeeping | `file-mover/src/lib.rs:573-594`, `:648-650`, `:743`, `:819`, `:941` | Worker 0 settles pending cancellations, discovers retained/destination deletions and automatic/source cleanup; delivery workers query candidates, then sleep 100 ms. Fixture cancellations are already Cancelled, deletion targets/manifests/transfers are absent and all delivery candidates are excluded. These SQL commands still run and may compete for the owner; no matching payload work should be started. |
| Housekeeping queries | `mover-store/src/cancellations.rs:119-156`; `deletions.rs:498`, `:559`, `:608`; `source_cleanups.rs:161`; `lib.rs:744-753`, `:1830` | Settlement selects Pending cancellations (or returns early while claims are active); discovery selects pending/eligible work. Unlike retry discovery, these fixture paths do not explicitly reconstruct every claim-bearing job. Their actual durations remain unmeasured. |
| Confirmation scope | `file-mover/src/admin.rs:1241`, `:1297-1320`; `file-mover/src/lib.rs:1754-1764`, `:2028-2038` | A user request through the observer, with a 2 s reply deadline, calls the writer for instance ID and sequence high-water. It can wait behind a long command even though its own SQL is small. |

**Duration:** no isolated retry-discovery duration has been measured yet. Source
inspection proves that this full reconstruction is scheduled repeatedly; the
runnable writer and deadline failures support that attribution but do not provide
a function-level trace. The next harness capture measures command availability,
not the time inside a particular Rust function. Do not substitute startup's
61.8 s or cumulative thread CPU for that missing measurement.

### Measurement-only recovery observation

After the original strict confirmation fails with `storage_unavailable` (or
observer `service_busy`), the harness now makes **GET confirmations only**, with
1/2/4/5/5… second backoff. It starts no new measurement probe after a 300 s
observation window; an already-started probe retains the existing bounded
transport/ownership-check timeouts. Display polling continues concurrently.
There is no clear POST after the strict failure. No request deadline, startup
1,200 s bound, logger setting or product behavior is changed.

`history_confirmation_availability_measurement` records the strict failure,
each probe's safe code/status/latency and either the first observed success,
window exhaustion, a nonretryable response or a diagnostic error. Timing is from
host monotonic `start()` return, after READY/health/identity checks; elapsed since
that observation is a **lower bound** on elapsed since the actual READY receipt.
A successful probe measures the first sampled successful command, not sustained
availability or the exact instant a writer scan finished. An exhausted window is
censored evidence, not proof the service can never recover. Unknown/private
error details remain withheld. The original assertion is always re-raised,
including when a later probe returns 200: the case and matrix still fail.

### Proposed separate product fix — user approval required

Recommend **bounded, incremental authoritative retry discovery with SQL screening
of completed handoffs before typed reconstruction**. Do not raise public admin
or SQLite busy timeouts and do not move authorizing commands to ReadStore.

1. Page by job ID, bounding **visited headers**, not merely returned candidates
   (a filtered `LIMIT` alone could scan the whole history). An initial proposed
   cap is 32 job headers / owner command, at most 8,192 file/claim rows for these
   maximum-sized jobs. Examine indexed per-job claim completion; skip typed
   loading when the existing Ready202 predicate is already established. Add
   indexes only if query-plan measurement shows they are needed.
2. Return a resumable cursor and candidate IDs/epochs; release the writer between
   pages so queued commands can run. Continue an unfinished discovery round
   promptly at alternating timer opportunities, rather than adding 2 seconds
   per page. New/high-ID and missing jobs must not wait through minutes of
   historical pages. Keep the existing late-file progress acceptance and test
   this explicitly at 10K256, rather than assuming paging guarantees it.
3. Keep candidate hints distinct from effect authorization. Recheck current
   writer state and custody before every effect, as today; preserve round-robin
   retry progress, reset epochs, partially claimed jobs, unfinished intents and
   cancelled jobs whose uncertain claims still need reconciliation. Do not
   exclude every cancellation indiscriminately. Startup corruption validation,
   including the corrupted-last-row control, stays unchanged. Today `claim_active`
   covers the whole retry pass (`file-mover/src/lib.rs:996-1000`) and blocks online
   clear globally (`:487-495`). Paging alone must not leave that fence continuously
   held: separate pure discovery from the effect-active interval, with a fresh
   writer check before an effect. Prove the unchanged clear/claim exclusion in
   tests before narrowing any active interval.
4. Before implementation, measure the existing `missing_retry_jobs` duration in
   an isolated Store benchmark on this exact fixture and time a scope queued
   behind it. After implementation compare output against the old predicate,
   assert a scope interleaves between deterministic discovery pages, and measure
   page latency, full-round time, sustained late-file progress and admin command
   availability. Rerun this unmodified strict manager acceptance on 228/modern.

The 32-header cap is a proposed implementation bound, not a claim of measured
sub-2-second performance. If it cannot preserve the late-file bound or owner
responsiveness, revise it before acceptance. This proposal authorizes no product
change; the coordinator/user decides the follow-up after the availability run.


## First passing history runs and modern fixture refusal (2026-12-10)

With #142 and the integer-selection correction, #141 `fd80c8d` passed 14/14
cases on 228 debug (`systemd-20261210T114156Z-1ea3bfe9`) and release
(`systemd-20261210T130553Z-b623b3da`), both labelled PARTIAL. Debug history
reported 628 admin requests, about 84 s daemon preflight and 61 s writer
validation. This is successful strict history acceptance on those two profiles,
not a full systemd/watchdog qualification claim.

Modern debug `systemd-20261210T142144Z-38fce7ff` passed 12/14 and refused
both history starts before population: the operator endpoint inherited a
subdirectory bind at `/` in the modern RootDirectory mount namespace. This is
separate from the resolved writer starvation: product refusal is correct.
The harness correction uses its existing prepared proc/dev/notify chroot
mounts, suppresses modern's redundant API/log-socket mounts for history units
only, verifies the effective settings, and records actual service mount ancestry
for socket/account/credentials on both managers. Details and result IDs are in
SYSTEMD-LIFECYCLE-LAB.md. No product safety check or strict history assertion
is relaxed. Modern reruns were pending at that point; the final passing runs
are recorded below. Earlier failed results remain historical evidence.


## Final #141 manager results (coordinator, 2026-12-10)

| Manager/profile | Harness head | Run | Result |
| --- | --- | --- | --- |
| 228 debug | `fd80c8d` | `systemd-20261210T114156Z-1ea3bfe9` | PARTIAL, 14/14 pass; large-history passed at both points |
| 228 release | `fd80c8d` | `systemd-20261210T130553Z-b623b3da` | PARTIAL, 14/14 pass; large-history passed at both points |
| Modern debug | `8446757` | `systemd-20261210T202822Z-1704c05e` | PARTIAL, 14/14 pass; large-history passed at both points |
| Modern release | `8446757` | `systemd-20261210T215649Z-d7f5e8b4` | PARTIAL, 14/14 pass; large-history passed at both points |

All used passing production gate `20261210T095231Z-702b2308` and qualification
gate `20261210T090343Z-9069bd12-nfs-qualification`, built on main `efc1ab2`.
Subsequent #141 changes were harness/docs only. The 228 runs remain attributed
to `fd80c8d`, not relabelled as `8446757`: `948d355` changed the modern history
unit layout and added mount evidence; `8446757` corrected that evidence check
for chroots and bounded its capture. **228 unit rendering was unchanged**.
The revised shared mount-evidence checker was not rerun on 228 by these records.

Reported debug history metrics were approximately **84 s preflight**, **61 s
writer full validation**, and **628 admin requests with no failures**. These
runs passed the strict startup/confirmation/clear and authenticated admin
HTTPS display-poll assertions; no measurement-only retry was credited as a pass.
The startup bound remains 1,200 s. The product cause and subsequent harness
defects are resolved for this tested matrix; earlier failed observations remain
preserved, and a large genuinely unfinished backlog still has the cost described
in RETRY-DISCOVERY.md.

Every run remains PARTIAL: watchdog-abort qualification and
`SD-GAP-TLS-ADMIN-SUITES` remain open. No production core-privacy, watchdog
enablement, full qualification or deployment approval follows. #143 remains a
separate branch; after #141 merges, merge main into #143 normally and rerun the
combined harness as directed by the coordinator.
