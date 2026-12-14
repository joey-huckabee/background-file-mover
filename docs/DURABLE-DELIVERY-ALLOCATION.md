# R04-3: destination allocation ordering

Current managed-chain protocol: see [the bounded batching amendment](#bounded-chain-batching-after-the-commit-profile-2026-12-15). The per-object order below remains the fallback and guarded-CLI protocol.

**Successor:** [R04-4 allocation recovery](DURABLE-ALLOCATION-RECOVERY.md) authors
per-job fencing/reconciliation and guarded inspection. Pending validation/review;
on its validated merge it supersedes this increment's temporary whole-daemon
pending-journal refusal. The historical cells/results below remain predecessor
evidence, not execution of the new recovery path.

Implementation candidate following [the approved design](DURABLE-ALLOCATION-DESIGN.md)
and [R04-2](DURABLE-CLAIM-ALLOCATION.md), merged as #158 (`8fe7435a`). This
adds recording/layout, payload staging and manifest staging. **Local results
are recorded below; they do not establish fresh SLES qualification or release
acceptance.** No results from #158 qualify this change.
RC-06 stays Missing and every FR gate stays Open. No deployment, operational
state conversion, source-deletion enablement or release is authorized.

## Ordering and scope

Each exclusive create now has its own durable allocation ID and descriptor:

1. In the existing supervised delivery child, observe the actual destination
   root, immediate parent and protected `.file-mover` namespace identities/modes.
   Check the child-held destination authority and the normal source claim first.
2. Send a bounded allocation event over the inherited session channel. The
   parent validates command sequence, job/root/file/attempt/path scope and the
   current source enrollment, instance/worker epoch and destination binding/pin.
   The writer checks authoritative membership/naming, cancellation, capacity and
   normal attempt/manifest preconditions; commit Prepared and consume the ID.
   Every existing row refuses prepare. Only actual writer completion produces
   the acknowledgement permitting the exclusive create.
3. Re-open/recheck the root, traversal chain, immediate parent, namespace and
   modes after prepare, before create, and again before a positive receipt.
   The child uses mkdir or CREATE/EXCL/NOFOLLOW/CLOEXEC. Sync the new object, its
   parent and the destination root, then capture its identity and actual mode
   (0700 directory / 0600 empty file). Commit the digest-bound positive receipt
   as Receipted through the same channel before returning to the filesystem
   caller. A dependent directory/file creation cannot use a merely Prepared
   parent. Pre-syscall refusal can retire Prepared with NoCreate on any filesystem.
   EEXIST can do so only after the pinned parent is proven non-NFS by fstatfs.
   NFS EEXIST, failed filesystem-type observation, EIO, lost acknowledgement and
   unknown outcomes keep the row; neither name nor apparent absence proves ownership
   or durable removal.
4. The child returns its existing normal transfer/manifest receipt after its
   existing custody rechecks. In one writer transaction, validate all matching
   Receipted records, write the normal transfer Intent / manifest phase 1 and
   attach the allocation records. Cancellation at this boundary retains the
   receipts and performs no copy/write/removal. Rollback restores every row
   and leaves no partial normal permission. Only after that transaction may
   copy or manifest writing run.

The recording directory, `.staging`, each `.staging/<file-index>` and each newly
created relative parent directory all use this order, parent before child.
Shared/provisioned directories keep their existing traversal checks; they gain
no new create/ownership receipt simply by being present. A matching Prepared
layout row prevents reuse of its inode. Identical positive shared layout receipts
can be attached by either dependent file; a consumed payload/manifest receipt
never grants a new allocation or attempt. Existing recording/staging identity
checks and no-clobber publication remain mandatory.

Within a parallel recording, allocation setup is serialized by a per-job mutex
before copy. This prevents two missing-name observations from preparing the same
shared mkdir. The mutex is outside the Store and does not batch writer commands;
copy, verification and publication stay parallel. Already prepared non-Intent
attempts bypass that mutex. A waiter rechecks stop/sibling halt before allocation.
The parent retains its existing supervised scoped-thread wait/progress coverage.

The daemon's native/loopback delivery sessions and guarded `--transfer-one` use
this protocol. Managed, source-authorized child create commands refuse the old
unjournaled form. Legacy unbound filesystem primitives/internal test fixtures stay
available for old recorded custody and compatibility controls; they are not the
managed executable's allocation path. No legacy row is retroactively adopted.

## Persistence, capacity and failure

No schema/dependency change: the schema-19 tables/codecs introduced by R04-1
already represent these classes. SQL remains confined to mover-store. Children
never open SQLite. Prepared/Receipted payload allocations reserve the claimed
file's measured size durably, replacing their optional in-memory capacity hold.
Payload prepare checks other files' holds plus the full claimed size before any
create, including a CLI first attempt with no hold. Directory/manifest prepares
add no reserved payload bytes and do not apply the byte-capacity gate: a lowered
limit must not prevent completion of an already charged manifest. Attachment
converts that reservation to the normal transfer ledger in the same transaction,
without double counting. Pending directory/manifest rows also block cancellation
settlement and history clear through the existing unresolved-allocation gate.

Prepare and receipt validate the selected allocation ID rather than scanning
retained jobs. Attachment validates one indexed selection of the supplied IDs;
directory ancestry is built once for the job, not once per component. Normal
metadata saves also refuse an attempt to bypass relevant unresolved rows. Typed
startup validation checks directory ancestry and payload/manifest root/parent
linkage in addition to the positive receipt and normal inode. Attached rows are
historical create facts: later recorded cleanup/discard is not missing-object
corruption, and history clear removes the linkage transactionally.

**There is no destination Retiring/removal path.** Retiring-before-rmdir remains
exclusive to the approved claim Release case. No teardown, error or cancellation
here deletes a directory/file or retires an uncertain destination row. Existing
publication/discard operations still require their separate normal authority.

Until R04-4, unresolved rows refuse daemon startup with AllocationRecoveryRequired,
even when a name looks absent. A clean interrupted stop can therefore require
reconciliation before starting again. This is the same unreleased-main limit as
R04-2: **no release/deployment between R04-2 and R04-4**. Read-only reconciliation,
operator-acknowledged retirement and exact-artifact closure remain R04-4/5/6.

The existing allocation-I/O fault test now expects that startup fence for all
exclusive-create uncertainties, including pre-open `manifest_allocate` failure.
Write/sync/read faults after an Attached manifest retain their normal recovery
expectations. All source/producers' reused-path and unknown-content assertions
remain; no deadline or assertion is relaxed to make the candidate pass.

## Authored controls (not execution evidence)

- Store: Prepared cannot authorize shared reuse or normal facts; all required
  receipts attach atomically with transfer/manifest facts; injected final writes
  roll back both normal facts and promotions; cancellation retains receipts and
  blocks settlement; false sync/digest refuses a positive receipt; two dependent
  files can attach the identical shared positive receipt in either order.
- Protocol: command/job/root/file/attempt/class scope, mandatory positive receipts,
  forbidden create-ack phases, bounded authority/root frames, quiet pre-create
  cancellation. Event frames have a 65,536-byte cap; normal reply/request limits
  and session command sequence remain unchanged. Event count is bounded from the
  existing 8,192-byte descriptor-path cap, not a smaller public filename limit.
- API: nested parallel delivery and restart/replay in both builds; sync-failure
  selectors are ignored by production. Qualification additionally checks EIO for
  every class and refuses foreign objects/symlinks placed at each class's
  exclusive-create boundary, preserving their contents and original source.
  A displaced/replaced staging parent after prepare refuses before a leaf can
  be created in either directory; traversal identity/mode checks are repeated
  before create and before the positive receipt.

The qualification crash test executes **48 cuts**, eight for each prefix:

| Prefix | Actual object selected |
| --- | --- |
| directory | Recording root directory |
| layout_staging | Recording `.staging` directory |
| layout_file_staging | File 1's `.staging/1` directory after file 0's normal receipt |
| layout_parent | First relative parent of `nest/deep/data` |
| payload | File 0's empty `1.part` |
| manifest | Empty `COMMITTED.part`, after all finals were published |

| Boundary suffix | State / required outcome |
| --- | --- |
| prepare_before_commit | That prepare rolls back. Recording root, manifest and the fixture's file-1 staging case recover because no unresolved predecessors remain. Base staging, relative parent and payload cases retain earlier Receipted directories and refuse startup. |
| prepare_after_commit / prepared | Prepared, no normal permission; startup refuses. |
| created | Prepared, exclusive create returned but sync/receipt did not; preserve object, refuse. |
| receipt_before_commit | Receipt rolls back to Prepared; preserve object, refuse. |
| receipt_after_commit / receipted | Receipted but unattached; preserve object, refuse. |
| attached | Matching normal fact and all required Attached rows; restart/replay completes using existing custody. |

The rendezvous records its PID. Before signaling a paused child, the harness
checks that its current PPid is the owned fixture coordinator. It kills only
that child/coordinator, waits for actual worker exclusion and uses read-only
inspection before restart. Held source bytes and producer-reused paths survive;
no payload/manifest write occurs before normal attachment. Safe per-cell labels
are printed, without paths or file contents. Production early returns from the
crash/collision test bodies are **not qualification**. These cells do not cover
remote applied-withheld RPCs, target visibility guarantees or final release.

## Coordinator commands and performance obligations

Use the existing gate SQLite build flags/environment. First build/select the
corresponding service executable; the API harness must execute that exact binary.
Run production and qualification builds separately (and debug/release as needed):

```sh
cargo test --manifest-path rust/Cargo.toml -p mover-store --lib tests::destination_allocations -- --nocapture
cargo test --manifest-path rust/Cargo.toml -p file-mover --lib delivery_worker::allocation -- --nocapture
cargo test --manifest-path rust/Cargo.toml -p mover-store --lib writer_scheduling -- --nocapture
cargo test --manifest-path rust/Cargo.toml -p mover-store --lib writer_queue -- --nocapture
cargo build --manifest-path rust/Cargo.toml -p file-mover
FILE_MOVER_TEST_EXECUTABLE="$PWD/rust/target/debug/file-mover" cargo test --manifest-path rust/Cargo.toml -p file-mover --test api destination_allocations -- --nocapture
cargo build --manifest-path rust/Cargo.toml -p file-mover --features nfs-qualification
FILE_MOVER_TEST_EXECUTABLE="$PWD/rust/target/debug/file-mover" cargo test --manifest-path rust/Cargo.toml -p file-mover --features nfs-qualification --test api destination_allocations -- --nocapture
```

Then fmt/clippy, full mover-store and mover-fs suites (including integration tests),
API/TLS, both fresh SLES gate modes and independent review. Re-run the existing
allocation-I/O diagnostic test in qualification, and the actual single-transfer
CLI controls, not only the new filtered tests.

```sh
cargo test --manifest-path rust/Cargo.toml -p mover-store --release --lib read_startup_at_ten_thousand_jobs_does_not_repeat_content_validation -- --ignored --nocapture --test-threads=1
cargo test --manifest-path rust/Cargo.toml -p mover-store --release --lib retry_discovery_ten_thousand_settled_jobs_benchmark -- --ignored --nocapture --test-threads=1
FILE_MOVER_TEST_EXECUTABLE="$PWD/rust/target/debug/file-mover" cargo test --manifest-path rust/Cargo.toml -p file-mover --test api sustained_sender_load::timer_retries_do_not_starve_under_sustained_sender_load -- --nocapture --test-threads=1
```

Coordinator WSL results at `b471812e`: fmt/clippy clean, mover-store 154/154,
mover-fs 81/81; release startup validation 17.55 s; retry discovery 581 ms,
queued scope 1.89 ms and accept 82 ms. Full API was **175/177**: the current-size
policy control hit its background-commit timeout and sustained load observed no
timer-driven late handoff. Each passed alone; that does not establish a flake.
These initial results predate the prepare-capacity corrections and their new
tests. The valid subsequent repetitions are recorded in the rerun ledger below.

The writer is one bounded shared command queue. The per-job layout mutex does
not hold that writer or guard timer claims, and every prepare/receipt releases
the writer before the next command. This rules out direct exclusion by that
mutex, but does not prove acceptable throughput: a single-file flat recording
adds six allocation commits before its normal transfer fact and two before its
manifest fact, with filesystem syncs between them. Those writes compete with
producer/timer claims and can delay commitment. The capacity corrections alone
do not claim to fix either timeout.

<a id="writer-contention-correction-execution-pending"></a>

### Writer contention correction

Coordinator follow-up at `b471812e`: sustained load failed in **both** full API
runs with four test threads, while passing 6/6 alone (about 70 s each). The other
full-run timeout was current-size commitment in one run and nested empty delivery
with source-space sampling in the other. #157/#158 full suites passed, including
172/172 twice on #158. The sustained failure remains a likely writer-throughput
regression, not accepted flaky evidence.

Same-host coordinator observation, **2026-12-14**, main `8fe7435a`: the full API
suite with four test threads was **171/172**. Its sole failure was
`background_multi_file_delivery_commits_after_202_without_more_requests`; sustained
load **passed**. This shows some background-commit timing noise exists on the
baseline too; its cause was not established. It does not explain away the
sustained comparison: the coordinator reports sustained passing **3/3 baseline
full-suite runs (#157/#158/main)** versus failing **2/2 #159 full-suite runs** at
`b471812e`. Test totals differ between heads; this comparison is about that same
sustained assertion, not an assertion that every baseline suite was clean.
See [the dated observation](TEST-FLAKE-ANALYSIS.md#2026-12-14-same-host-api-baseline-and-r04-3-sustained-regression).
`5f905798` adds the fair-writer correction below. These are the initial baseline
observations; the cumulative comparison and later runtime results follow below.

The old single 32-command FIFO gave no source-claim reservation. Each Store call
from the serialized claim thread rejoined the queue behind already admitted
ordinary work; its multi-call Observe/Prepare/Receipt/Attach/Apply sequence paid
that delay repeatedly. Destination journal commands added durable commits to
that competing stream. The per-job mutex was not the writer lock, but removing
it alone would not remove those repeated FIFO waits (and would reintroduce shared
mkdir races). No individual SQLite/fsync stall can be preempted by scheduling.

The correction preserves all prepare/receipt/normal-attachment transactions and
the per-job layout mutex. The same SQLite owner now has two bounded lanes:
31 ordinary commands plus one reserved source-claim command, still **32 queued
commands total**. Only the actual `mover-local-claim` dispatcher enters a scoped,
thread-local claim turn, covering both producer claims and timer passes (including
paged discovery). Delivery/admin/read/advisory replay work stays ordinary. No
external producer can select a lane. Both lanes remain FIFO internally; when
both have work the owner alternates commands, never drains a lane first. Thus
an admitted claim waits for the current operation plus at most one ordinary
operation, and a waiting ordinary command gets service between claim commands.
The ordinary lane still has its own queued predecessors. The existing claim-loop
producer/timer alternation, child budget and pass-end idle discovery stay intact.

A coalesced wake channel retains the real owner's liveness-aware idle receive;
it carries no commands and adds no polling when the watchdog is off. Closure
still disconnects pending callers. Advisory replay hints retain nonblocking
queue-full refusal and their five-permit limit, using only the ordinary lane.
The claim scope cannot move to another thread and restores its predecessor on
nested exit or unwind. It conveys no SQL/effect authority and owns no writer
lock during child or filesystem waits.

The new deterministic regression drives the **actual Store owner**: hold one
owner command, fill all 31 ordinary slots with real autocommit SQLite writes,
then enqueue a real scoped Store::call from a claim thread. It requires the
claim to run before that backlog, replenishes waiting claim work, and checks
alternation plus the exact persisted row order. The old FIFO drain ordering
fails that assertion. Additional controls cover scope restoration, nonblocking
hint refusal with a full ordinary lane, reserved admission, wakeup and receiver
closure. Coordinator execution is now recorded below. No deadline/assertion is
relaxed, and no wall-time acceptance is claimed from a deterministic queue-order
test.

### Local rerun ledger (2026-12-14)

Coordinator WSL namespace results, four API test threads, with per-worktree Cargo
target directories for the valid reruns. Local libtest results are not SLES gate
evidence; no run/artifact IDs were supplied for this ledger.

| Head / valid run | Full API result | Sustained result |
| --- | --- | --- |
| `5b1be2d1` A (fair claim lane plus fmt) | FAILED: sustained (api.rs:8252) and `background_multi_file_delivery_commits_after_202_without_more_requests`. | Failed. |
| `5b1be2d1` B | **177/177**. | Passed. |
| `5b1be2d1` C | **177/177**, one additional valid run. | Passed. |
| `1ce31068` 1 (test-only timeline) | **179/180**; only the background multi-file commit test failed. | Passed. |
| `1ce31068` 2 | **180/180**. | Passed. |
| `1ce31068` 3 | **180/180**. | Passed. |
| `1ce31068` 4 | **180/180**. | Passed. |

**Excluded:** two further attempts were invalidated because #159 and main shared
a Cargo target directory. They are not passes or failures and contribute to no
comparison or acceptance tally.

At `5b1be2d1`: mover-store **160/160**, mover-fs **81/81**, release READ_STARTUP
**17.03 s**; retry discovery **584 ms**, queued scope **1.72 ms**, accept **80 ms**.
Sustained alone passed **5/5**, roughly **59–62 s**, previously about 70 s. At
`1ce31068`, sustained passed **4/4 full-suite runs**; one of those full suites
still had the separate baseline background-commit failure.

Through `1ce31068`, the sustained failure tally was **2/2 pre-fix**, **1/7
post-claim-lane**, and **0/6 baseline main/#157/#158**. Those seven valid
post-claim-lane full runs are `5b1be2d1` A/B/C (one failure, two passes) plus all
four `1ce31068` runs (four passes). Adding the two `ae09e357` runs below makes
the current post-claim-lane tally **2 failures / 9 valid full runs**. Both
shared-target attempts remain excluded.

Same-host main `8fe7435a` had the background multi-file commit failure in **2/4
main full runs on 2026-12-14**, while that test passed alone. It is a pre-existing
main timing flake, tracked [under its own entry](TEST-FLAKE-ANALYSIS.md#2026-12-14-main-background-multi-file-commit-timing-flake).
It does not turn the separate sustained regression into accepted noise. The
fair-lane results improved, but the second sustained failure at `ae09e357`
confirms that the remaining throughput regression is not resolved.

**Separate follow-up, not in #159:** runtime instrumentation for retry due times,
discovery-pass times/outcomes and writer queue depths/waits, so a future sustained
failure can be attributed with logging OFF. The test-only timeline does not
provide those private runtime records. No acceptance assertion is relaxed here.

[R04-2's last measurements](DURABLE-CLAIM-ALLOCATION.md) were startup 17.65 s
versus same-host main 16.73 s; discovery 640 ms, scope 1.94 ms, accept 123 ms,
with the discovery increase unattributed. Those are a predecessor, not evidence
for this change. Expect extra writer/fsync traffic: each new object has separate
prepare/receipt commits, then one normal-fact/attachment commit. Preparation
serialization can also affect small-file throughput and needs measurement.

### Failure-only sustained timeline (test-only)

The current `5b1be2d1` / `1ce31068` results are in the rerun ledger above.
The three new diagnostics controls account for the API count increasing from
177 to 180; this is test-only instrumentation, not another writer-policy change.

The sustained test now pins its monotonic load start/planned end/actual exit,
sender release, per-file write completion, first observed claim and handoff,
and visible missing-file probe-state changes. These reuse the existing file
lookups and status replies. First-write/claim milestones survive the bounded
recent-event ring; failure output includes omission counts and a paired wall/
monotonic clock sample. No extra request, sleep, service log setting or runtime
probe is introduced; assertions and deadlines are unchanged.

On failure, `SUSTAINED_FAILURE load_timeline` / `load_event` prints that test-side
history. Existing stderr, when already enabled, can additionally supply up to
128 sanitized `service_event` entries: fixed retry/discovery codes and numeric
time/job/file/count only. Logs are lossy; absent events never prove no pass.
The new parser controls plant secret-like text and verify it is not echoed.
Run them with the existing test environment:

```sh
cargo test --manifest-path rust/Cargo.toml -p file-mover --test api load_diagnostics::timeline::tests -- --nocapture
```

**Test-only visibility limit:** logging-OFF production exposes missing-file
`last_seen_at` through job status, but not private `JobState.due`, each discovery
pass, writer queue depths or claim-lane waits. The failure header explicitly
marks these unavailable. Probe-state changes are not relabelled as discovery
passes, and a file's first absent-name probe is an upper bound on the claim
rename, not its exact time. Exact private due/pass/wait records with logging OFF
require runtime instrumentation, explicitly deferred to the follow-up outside
#159. This commit adds none and does not claim those records are observable.

The historical 10K×256 fixture has an empty journal. It checks preservation of
#140/#142 performance, not full retained-journal startup cost. Full journal scale,
worst-case deep layouts, queued command latency under new live allocation load,
remote failure cells and final-artifact results remain R04-6 evidence obligations;
none is claimed by a passing old-history benchmark.


## Definite NoCreate correction (PR #159, execution pending)

Coordinator reported production CI run `49406207266`, job `152069031855`, failing
`native_listener::admin::admin_retry_delivers_a_reviewed_job_and_replays_its_receipt`:
a foreign recording directory caused `staging_directory_create errno=17 EEXIST`.
The failed mkdir left a Prepared row, so the interim Store refusal blocked the
test's existing stop / fixture-owned collision removal / reviewed retry. Local
checks had omitted the `tls` integration binary; those earlier results do not
prove that suite passed.

The destination journal now accepts an explicit **NoCreate** event, bound to the
current child/session sequence, exact preparation and allocation scope. After a
valid preparation acknowledgement, a pre-syscall refusal (including the existing
qualification-only before-effect fault) can report NoCreate on any filesystem.
An exclusive mkdir/openat returning EEXIST can do so **only on a proven non-NFS
parent** (`fstatfs(parent).f_type != 0x6969`). On NFS, lost MKDIR replies plus replay
after a duplicate-request-cache miss can return EEXIST for our own creation; that
is uncertain, not NoCreate. Failed fstatfs also retains Prepared. A local flag is
cleared **before** invoking the syscall;
EIO, timeout, interruption, lost replies, failure opening a directory after mkdir,
and any sync/receipt failure after successful creation cannot produce this proof.
The writer atomically retires only that exact Prepared row with no receipt and
keeps the allocation sequence consumed. It never removes the foreign object or
adopts it. Both the supervised child and the local guarded transfer CLI use this
path; normal delivery diagnostics/review/retry semantics continue. Successful
creates add no writer commands or transactions; discovery cadence and claim-lane
fairness are unchanged. No fresh performance result is claimed for this correction.

NoCreate may also be lost: before its metadata commit the Prepared row remains
fenced; after an applied commit/withheld acknowledgement, authoritative reopen
finds the retirement. The child cannot perform a create after sending NoCreate.
Earlier **positive** directory receipts, if any, are not discarded just because a
later object was not created. Such remaining uncertainty still uses the interim
whole-daemon fence until R04-4; this correction is not startup reconciliation.

Authored controls cover all destination classes, consumed IDs and payload-byte
reservation release, rollback and applied acknowledgement loss, forged/Receipted/
Attached refusal, EEXIST versus ambiguous native errors, private event framing,
two qualification NoCreate commit cuts and a production API collision / restart /
reviewed retry with exact receipt replay. The existing TLS regression additionally
checks that foreign bytes survived and no staging directory was created. Existing
foreign/symlink/pre-syscall-change and manifest-before-effect controls distinguish
definite non-creation from created-but-unreceipted objects. No assertion or deadline
is relaxed; no dependency/schema change is introduced.

Run with the gate SQLite flags/namespace and exact matching production and
qualification service binaries, including the previously omitted test binary:

```sh
cargo test --manifest-path rust/Cargo.toml -p mover-store --lib destination_no_create -- --nocapture
cargo test --manifest-path rust/Cargo.toml -p mover-fs --lib allocation::tests -- --nocapture
cargo test --manifest-path rust/Cargo.toml -p file-mover --lib delivery_worker::allocation -- --nocapture
cargo build --manifest-path rust/Cargo.toml -p file-mover
FILE_MOVER_TEST_EXECUTABLE="$PWD/rust/target/debug/file-mover" cargo test --manifest-path rust/Cargo.toml -p file-mover --test api definite_recording_collision -- --nocapture
FILE_MOVER_TEST_EXECUTABLE="$PWD/rust/target/debug/file-mover" cargo test --manifest-path rust/Cargo.toml -p file-mover --test tls native_listener::admin::admin_retry_delivers_a_reviewed_job_and_replays_its_receipt -- --exact --nocapture
```

Then qualification NoCreate/collision/EIO/crash controls, full store/fs/API/**tls**,
fmt/clippy, fresh SLES production + nfs-qualification gates and review. Cargo is
unavailable to the worker: the TLS scenario and authored Rust controls have **not**
been executed here. R04-4 remains separate; no release gate/RC-06 status changes.


## Writer-turn reduction after `ae09e357` (2026-12-15; execution pending)

Coordinator results on `ae09e357` (NoCreate + fmt): store **163/163**, fs **82/82**,
TLS **39/39**, the previously failing TLS admin retry **3/3**; release READ_STARTUP
**16.85 s**, retry discovery **554 ms**. API full run 1 was **182/182**; full run 2
failed sustained. The post-claim-lane comparison is now **2/9 failures**, baseline
main/#157/#158 **0/6**. No result from this new optimization is included in that tally.

The failure-only timeline showed all 16 late files written around load +2.0 s,
probe changes at +2.1–5.6 s and continued claims at roughly 2.4 s intervals:
reported examples include job 3 files 2/3 at +7.3/+10.2 s, job 2 at
+12.5/+14.1/+15.6 s and job 5 at +36.2/+40.8/+42.5/+44.7 s, followed by
WindowExit / NoTimerHandoff at +45.0 s. These observations show slow completion,
not a stopped claim loop. The assertion requires **all four** late handoffs before
the window ends; a source-name disappearance is an observation, not by itself a
persisted full-job handoff or per-command writer-wait measurement.

### Counted paths

Main for this comparison is `8fe7435a` (#158). Let **S** be 1 when size checking
adds the old initial claim lookup (legacy always checks), **R** be 1 for a timer
retry, **D** the number of newly created destination directories for that file,
and **E** the existing shared relative-parent directories visited. Counts below
are successful allocation/setup paths, excluding job admission, dispatcher/
discovery work, custody open/pinning and the unchanged copy/verification/
publication/status operations. A writer *command* includes read-only owner turns;
it is not necessarily a WAL commit or fsync.

| Work per file/object | Main `8fe7435a` | #159 `ae09e357` | This optimization |
| --- | --- | --- | --- |
| Fresh claim owner commands, including `finish_claim` | `8 + S + R` | `8 + S + R` | **4** |
| Claim allocation durability commits | Prepare, receipt, attach: **3** | **3** | Prepare, receipt+attach: **2**; finish remains one separate commit in every version. |
| Destination allocation/save commands and commits before copying | Normal transfer save: **1** | **`2D + 3`** (each directory prepare+receipt, payload prepare+receipt, normal Attached save) | **`2D + 3`**, unchanged barriers for newly created directories/payload. |
| Delivery file-state reads before allocation | **3** for file 0; **4** for later new files (includes anchor) | Same, plus **E** Existing proof turns | **1** read snapshot, plus only uncached Existing proofs. At most 16 Attached proofs are cached. |
| Capacity hold / eventual token release | **1 + 1** when limits are configured | **1 + 1** | **1 + 1**, unchanged actual-child-lifetime ownership. |
| Empty manifest allocation + Attached save (per job) | Normal phase-1 save: **1** | Prepare+receipt+Attached save: **3** | **3**, unchanged; subsequent manifest write/publication barriers are unchanged. |

Thus a flat first file (`D=2`, unchecked producer) costs **14** claim+setup owner
turns on main, **20** at `ae09e357`, and **14** after this change, including the
configured capacity hold/release but excluding the common work named above.
The source timer path itself drops from **9 to 4** turns (unchecked), not merely
another priority adjustment. The store benchmark uses a nested first file
(`D=3`) and counts delivery setup **14→12**; an existing shared-parent snapshot
control counts its separate state/proof reads **5→1**. These are authored
command-count expectations, not executed timing or full-suite acceptance.

### Changes and safety

`claim_start_state` returns the job, current claim and matching-allocation presence
in one serialized read turn. Existing unfinished intents keep the fresh pre-Apply
recheck; completed claims still return without reopening producer names. A fresh
claim uses the authoritative combined commit result instead of re-reading the
just-committed normal intent. The redundant early timer admission transaction is
removed; `prepare_claim_allocation` still samples admission inside its writer
transaction immediately before durable preparation, and attachment samples again.
No timer due time, pass budget, discovery cadence, assertion or deadline changes.

The positive, authenticated, fully exited allocation child's receipt and normal
claim attachment commit atomically. Apply is dispatched only after that commit.
A savepoint around normal-intent admission lets cancellation/deadline/capacity
refusal commit **Receipted only**, preserving the original Retiring-before-rmdir
path and producer error codes. An unexpected SQL error rolls the whole combined
transaction back, leaving Prepared/uncertain, never normal source-effect permission.
The old separate receipt/attach Store APIs remain for explicit transition controls
and older/unresolved states; the live successful path uses the combined API.

For the successful path, `claim_allocation_receipt_after_commit` and the parent
`claim_allocation_receipted` cut now mean **Attached + unfinished normal claim**,
so restart uses normal recovery. Before the combined commit (including the
attach-before-commit cut), rollback leaves **Prepared**, with no normal intent.
The qualification crash assertions name these new states; no crash cell is dropped.
The refusal path still durably represents Receipted and Retiring. Historical
R04-2 evidence is not relabelled as execution of the combined path.

`delivery_file_state` batches cancellation, claim, current attempt, optional
anchor and bounded directory-proof reads in one owner turn. Only already-**Attached**
directory receipts can skip a later child/writer Existing exchange. The child
checks the current job/path, inode/device/owner and exact mode against the snapshot,
and retains fresh named root/parent/namespace/ancestry checks. Prepared/Receipted,
legacy, uncached or beyond-cache-limit directories use the existing writer protocol.
A changed cached identity/mode refuses; it is never adopted. Cache data is sent
only with Prepare; advisory data exceeding its unchanged 32 KiB assignment bound
falls back to the original request (not the larger manifest frame allowance).

We deliberately retain prepare/receipt barriers for **new** directories: a child's
parent-inode descriptor cannot be guessed before that parent is created, and
its positive receipt must commit before a child is created inside it. This patch
does not batch across that effect boundary or acknowledge an undurable receipt.
It reduces redundant owner turns and one claim commit instead. Writer priority,
serialization, layout exclusion, shutdown custody and the NoCreate correction stay.

### Validation and commands

Authored controls cover owner-command budgets, the Store-only microbenchmark,
combined-commit SQL rollback / applied acknowledgement loss, preserved refusal
receipts, cached-only-Attached selection, cancellation, changed job/inode/mode,
no socket traffic on cache hits and the unchanged private request bound. Use the
coordinator's gate SQLite flags/namespace and per-worktree target directories:

```sh
cargo test --manifest-path rust/Cargo.toml -p mover-store --lib claim_allocations -- --nocapture
cargo test --manifest-path rust/Cargo.toml -p mover-store --lib destination_allocations -- --nocapture
cargo test --manifest-path rust/Cargo.toml -p mover-store --release --lib allocation_writer_commands_per_file_benchmark -- --ignored --nocapture --test-threads=1
cargo test --manifest-path rust/Cargo.toml -p file-mover --lib delivery_worker::allocation -- --nocapture
cargo build --manifest-path rust/Cargo.toml -p file-mover --features nfs-qualification
FILE_MOVER_TEST_EXECUTABLE="$PWD/rust/target/debug/file-mover" cargo test --manifest-path rust/Cargo.toml -p file-mover --features nfs-qualification --test api claim_allocations -- --nocapture
```

Then fmt/clippy, full store/fs/API/**tls**, three full API repeats plus sustained
repeats, READ_STARTUP / 10K retry-discovery benchmarks, both fresh SLES gates and
independent review. The microbenchmark reports synthetic Store-only commands and
elapsed time; it performs no payload I/O and cannot replace the concurrent load
runs. Cargo is unavailable to the worker. New Rust execution, timing improvements
and resolution of the 2/9 sustained failure remain **unverified** until those runs.
R04-4 remains a separate branch; no gate, RC-06 or interim release hold is closed.


## Non-NFS-only EEXIST proof (review correction, 2026-12-15)

`exclusive()` now inspects the held parent FD after EEXIST. Only a successful
non-NFS filesystem-type observation permits that negative receipt. NFS (`0x6969`)
and an unobservable type preserve Prepared and the interim startup fence. This
applies to all destination classes, including exclusive files. Pre-syscall
failure is still definite on either filesystem because no create call ran.
There is no name-based inference, cleanup, adoption or extra successful-create
writer turn. Earlier local collision/TLS results do not qualify NFS NoCreate.

The qualification-only `FILE_MOVER_QUALIFICATION_DESTINATION_NFS_EEXIST=1`
selector forces the conservative NFS policy for a local EEXIST. It cannot relax
a real NFS refusal and production does not read it. The API control checks that
the collision and original source bytes survive, startup refuses after EEXIST,
and pre-syscall failure still retires its Prepared row. Production runs check
that the selector is ignored. An additional ignored qualification filesystem
control requires an explicit disposable NFS directory, verifies its real fstatfs
type and checks that a supplied EEXIST never calls NoCreate. It performs no create
or delete on that mount; this tests classification, not RPC/DRC loss reproduction.

```sh
cargo test --manifest-path rust/Cargo.toml -p mover-fs --lib allocation::tests -- --nocapture
cargo test --manifest-path rust/Cargo.toml -p mover-fs --features nfs-qualification --lib allocation::tests -- --nocapture
FILE_MOVER_TEST_NFS_DIRECTORY=/your/disposable/nfs/fixture cargo test --manifest-path rust/Cargo.toml -p mover-fs --features nfs-qualification --lib nfs_exclusive_eexist_never_reports_no_create -- --ignored --nocapture
cargo build --manifest-path rust/Cargo.toml -p file-mover --features nfs-qualification
FILE_MOVER_TEST_EXECUTABLE="$PWD/rust/target/debug/file-mover" cargo test --manifest-path rust/Cargo.toml -p file-mover --features nfs-qualification --test api nfs_eexist_policy_fences_but_pre_syscall_no_create_remains_valid -- --nocapture
```

Run the API control with the matching production binary/feature set as well.
Authored tests remain execution-pending here (Cargo unavailable). Full throughput
and TLS reruns requested for the preceding commit still apply; none is credited
by this correction.

**R04-4/#160 rebase obligation:** recovery records retain their old worker epoch.
The NoCreate authorization-equality check deliberately refuses those old-session
records rather than silently retiring them through a new worker. Preserve that
fence and the recovery design's never-NFS rule; this correction grants no replay
or adoption authority. R04-4 remains separate and no release gate closes.


## Writer batching results and signal-stop investigation (2026-12-15)

Coordinator measurements at `3febffd9` (`8cb60218` + fmt), WSL namespace:

| Check | Reported result |
| --- | --- |
| Store / fs / TLS | **168/168**, **82/82**, **39/39** |
| READ_STARTUP release writer validation | **16.63 s** |
| Retry discovery release | **552 ms** |
| Source command microbenchmark, 16 files | **9→4 commands/file**, **6887→4401 ms** |
| Delivery setup microbenchmark, 16 nested first files | **14→12 commands/file**, **12336→12640 ms**; fewer commands did **not** improve this sample's elapsed time. |
| Sustained test in three full API runs | **3/3 passed** |
| Full API run 1 | Only `background_multi_file_delivery_commits_after_202_without_more_requests` failed (also observed on main). |
| Full API run 2 | **182/182** |
| Full API run 3 | Failed the signal-stop success assertion in `destination_allocations::destination_sync_failure_fences_without_copy_and_production_ignores_selectors`. |

At `629077d3`, that destination test passed **5/5 alone** (~15 s each). These
results are coordinator-reported, not worker executions; no finalized gate pack
or run IDs were provided. The three sustained passes are evidence of improved
concurrent progress, not grounds to hide the new shutdown failure. They do not
qualify the later NFS EEXIST correction. Earlier 2/9 claim-lane failures remain
historical evidence; do not combine changed-head populations into one rate.

### Expected stop semantics (code inspection; product unchanged)

A destination sync failure leaves an uncertain allocation journal and may move
the **job** to ReviewRequired. That is not itself a lifecycle error stop:

- `delivery_worker::deliver` returns the failure and suppresses new informational
  problem generation when the service is already stopping.
- The delivery loop in `lib.rs` records a problem and `delivery_failed` retry/
  review metadata. Merely receiving a delivery error does **not** call
  `Lifecycle::request_failure`. Those metadata writes do not require the pending
  allocation to be reconciled or deleted. An actual failure of those writes
  *does* record `delivery_problem_persist_failed` / `delivery_retry_persist_failed`
  (and corresponding specialized reasons), even during drain. Store owner calls
  wait for actual owner replies; queue pressure alone is not a command timeout.
- `Worker::drop` requests stop, preserves custody and joins workers; an actual
  join panic records a failure. `serve_inner` returns `lifecycle.result()` after
  those joins. `Lifecycle::request_failure` preserves the first failure; a later
  signal/operator stop cannot clear it or restart the shutdown deadline.

Therefore a requested stop with only a pending fence and successfully drained
workers should exit **0**, leaving state/objects intact and subsequent startup
refused under the interim rule. A distinct lifecycle/persistence/panic failure
still exits **1** by the existing #134 contract; a signal termination is a
separate observed outcome. A clean stop must not be redefined as exit 1 solely
because the allocation is fenced. The test's exact `status.success()` assertion
and 5 s stop bound remain unchanged. There is not enough evidence yet to identify
which outcome occurred in full run 3: its old assertion printed neither status
nor stderr. The load-only failure remains **unresolved**, not an accepted flake.

### Failure-only diagnostics

The API fixture signal-stop helper now names the requested signal, observed exit
code/signal/core-dump flag and bounded sanitized service stderr tail on failure.
It reads at most 64 KiB from a nonblocking pipe, retains the last 8 KiB and emits
at most 4 KiB of fixed diagnostic vocabulary (including known lifecycle reason
codes). An inherited stderr FD cannot cause an EOF wait. Existing diagnosed
fixtures reuse their bounded capture; capture loss/setup failure is named rather
than treated as absence of an error. No success-path pipe draining, extra service
requests, signals, sleeps, logging activation, assertion or deadline changes.

Controls cover secret/path/JSON redaction, retained first-reason vocabulary,
bounded reads and a live inherited pipe without EOF. The next failed full run
can distinguish an exit-1 service reason from signal death. Product changes or
an intentional non-zero expectation require that evidence; none is invented here.

```sh
cargo test --manifest-path rust/Cargo.toml -p file-mover --test api stop_diagnostics -- --nocapture
# With the matching executable/feature set and gate SQLite flags:
cargo test --manifest-path rust/Cargo.toml -p file-mover --test api destination_allocations::destination_sync_failure_fences_without_copy_and_production_ignores_selectors -- --exact --nocapture
```

Repeat the full API load as requested. Cargo unavailable here; new controls are
not recorded as executed. No FR/RC-06 or custody/shutdown policy status changes.


## Nested delivery residual latency: controls, not a relaxed bound (2026-12-15)

Coordinator reported at `629077d3`: full API run 1 **183/183**; run 2 failed
`enabled_source_space_native_sample_allows_nested_empty_delivery_without_double_charge`
at its unchanged **10 s post-202 commitment bound**. It also failed once at
`b471812`; coordinator has not observed it on main in approximately eight full
runs. No run ID or per-phase timing for the failed job was provided. This remains
a possible #159 regression, not accepted main noise or proof of its precise cause.
The nested job creates `sub/data` plus an empty file. New layout creates still
have mandatory journal traffic, which the earlier delivery microbenchmark did
not compare to main. The source batching result does not remove that difference.

### Main-equivalent command control

The nested first-file Store benchmark now has three modes on the same current
binary/fixture, with three new directories and one empty staging file:

| Mode | Owner commands/file | Composition |
| --- | --- | --- |
| `MainEquivalent` (`8fe7435a` call sequence) | **6** | 3 state reads + capacity hold + normal transfer save + hold release; no allocation journal writes. |
| `BeforeBatching` (#159 before `8cb60218`) | **14** | 3 state reads + hold + 8 per-object prepare/receipt commands + Attached save + hold release. |
| `Batched` (`8cb60218` onward) | **12** | 1 state snapshot + hold + 8 per-object prepare/receipt commands + Attached save + hold release. |

The mode is a Store-call **equivalence control**, not execution of the old Store
implementation or main's filesystem path. The legacy empty-journal save still
permits this control without changing product policy. Counts include read-only
owner turns; timings exclude real filesystem effects. Existing successful claim
counts (9→4 for unchecked timer claims) do not make nested destination allocation
as cheap as main. The earlier delivery time sample (12336→12640 ms for 16 files)
showed no speedup despite 14→12 commands. New six-command timings are pending.

### Why the proposed all-directory batch is not applied

The approved design's [writer ordering](DURABLE-ALLOCATION-DESIGN.md)
requires each positive parent receipt to commit **before creating a dependent
child**. A child's canonical Prepared descriptor includes its immediate parent's
actual inode and modes. Those facts do not exist before that parent is created.
Preparing all unknown parents up front would require speculative descriptors;
creating the chain and committing all receipts at the end would violate the
receipt-before-child crash proof. This patch does neither. Per the coordinator's
explicit fallback, retain the per-directory barriers and record their cost.

A different dependency-aware protocol could potentially combine receipt of an
already-created parent and preparation of its next child in one transaction,
committing before the next create. That is distinct from an all-prepares /
all-receipts batch and from the current synchronous AllocationSink receipt ack.
It would need new protocol/order/crash controls; no such optimization or latency
improvement is claimed by this measurement change.

Existing shared relative parents already return before prepare/exclusive create:
they pass fresh authority/ancestry/identity checks, using an Attached witness or
the existing writer lookup. No allocation intent or receipt is added for them.
Recording, first-file staging and per-file staging directories are exclusive:
EEXIST is not permission to skip a foreign/uncertain collision. Their authority
rules and the NFS EEXIST refusal remain unchanged. No adoption is introduced.

### End-to-end same-host, same-harness measurement

`destination_allocations::nested_two_file_delivery_latency` is an ignored,
three-sample **alone** measurement using the actual selected executable. It
recreates the native source-space configuration and nested/empty payloads,
measures submission/admission+claim time, post-202→recorded Committed time and
total time, then checks delivered bytes, zero-length output, 17-byte source
accounting, replay and clean stop. Startup, fixture setup and final checks are
outside the timing. Status polling remains 20 ms; the original 10 s bound and
original non-ignored test are unchanged. Only numeric durations/counters and a
validated `main`/`candidate` label are printed, never executable paths or IDs.

Build the baseline **`8fe7435a`** and candidate service binaries separately in the
same release profile with the usual gate SQLite flags and separate target dirs.
Keep this candidate checkout/test harness for **both** commands below, run one
at a time on an idle host, and set the absolute executable paths to those builds.
Do not interpret the current Store control as an actual-main latency result.

```sh
cargo test --manifest-path rust/Cargo.toml -p mover-store --release --lib allocation_writer_commands_per_file_benchmark -- --ignored --nocapture --test-threads=1
FILE_MOVER_TEST_MEASUREMENT_VARIANT=main FILE_MOVER_TEST_EXECUTABLE=/absolute/main-release/file-mover cargo test --manifest-path rust/Cargo.toml -p file-mover --release --test api destination_allocations::nested_two_file_delivery_latency -- --exact --ignored --nocapture --test-threads=1
FILE_MOVER_TEST_MEASUREMENT_VARIANT=candidate FILE_MOVER_TEST_EXECUTABLE=/absolute/candidate-release/file-mover cargo test --manifest-path rust/Cargo.toml -p file-mover --release --test api destination_allocations::nested_two_file_delivery_latency -- --exact --ignored --nocapture --test-threads=1
```

Repeat alternating main/candidate if host drift is suspected. **No before/after
latency numbers are available yet.** Cargo is unavailable here; controls and
counts remain execution-pending. Run the full API suite to assess the original
under-load failure separately: an alone measurement cannot qualify loaded
latency. No performance exception, release gate closure or bound change is made.


## Measured nested delivery regression and phase profiling (2026-12-15)

Coordinator's same-host release measurements, two alternating rounds of three
samples each (baseline `8fe7435a`, candidate `1d93b62e`; fmt successor `adb36e0c`):

| Measure | Main | Candidate | Difference |
| --- | --- | --- | --- |
| Post-202→recorded Committed, ms | 2063 / 2268 / 2010 / 2443 / 2134 / 2129 | 2892 / 2984 / 3192 / 2980 / 3176 / 3688 | Mean **2174.5→3152.0 ms**, **+977.5 ms / +45.0%** |
| Mean admission+claim | ~1339 ms | ~1276 ms | ~63 ms faster, not the source of the post-202 regression. |
| Mean submission→commit | ~3514 ms | ~4429 ms | ~915 ms slower. |
| Status polls | ~101 | ~147 | More observed elapsed delivery time; not an extra writer command count. |

This is an actual candidate regression in the reported alone measurement, not
just a command-count estimate. Earlier three full-suite sustained passes do not
resolve it. There is **no attribution or new residual-after-fix number yet**.
The 10 s loaded assertion remains unchanged; no inherent-cost exception is claimed.

### What inspection does and does not establish

The ordinary fixture leaves `delivery_file_concurrency=1` (the shared default).
That path calls setup with no per-job layout mutex, so mutex contention cannot
explain this particular serial measurement. Parallel runs do use the mutex.
Allocation events reuse the existing session child; a prepare or receipt does
not spawn another process. The parent's 100 ms socket read timeout is not a
per-event sleep: reads can return as soon as bytes arrive. The existing 100 ms
delivery-loop idle sleep is once per outer dispatch loop, not once per allocation.
The watchdog scope polling/backoff branch is gated by a tracked probe; it is
not the ordinary non-systemd measurement path. None of those observations
establishes whether the extra time is SQLite sync, child fsync, queue/scheduler
wait, parsing/authority checks, transport or another phase.

### Qualification-only profiling transport

`mover_fs::delivery_timing` is a production no-op (no environment/clock/endpoint
state; a zero-size control covers this). In a qualification build only, the
harness may opt in with `FILE_MOVER_TEST_DELIVERY_TIMINGS=1`. It creates a private
local directory and mode-0600 Unix datagram socket, and passes that directory to
the service as `FILE_MOVER_QUALIFICATION_DELIVERY_TIMINGS`. All participating
processes verify the private owner/mode/local filesystem/socket before connecting.
Telemetry uses **nonblocking datagrams**, never the child's stdout/stderr framing,
never a Store write or a file/fsync during the measured phases. Send failure
cannot fail/delay a transfer, change custody or grant an effect. Enabled local
clock/serialization/send work still has measurement overhead; calibrate below.

Each row has version, process/sequence, fixed role/stage, numeric job/file/
allocation IDs, start Unix microseconds and optional monotonic elapsed microseconds.
A scope's end row is emitted on return **or error**; it is not proof of success.
Unix start times permit timeline correlation; elapsed spans use Instant. Clock
adjustment can spoil cross-process ordering; reversed COMMIT/window brackets
refuse analysis. SQLite checkpoint points intentionally carry job 0/file -1/
allocation 0 (their callback has no descriptor); correlate their serialized
owner order and class labels, not an invented per-file identity.

At most 4096 rows per process plus a cap marker are attempted. The test collector
retains at most 1 MiB/sample, rejects oversized/capped/malformed rows or sequence
gaps/duplicates, requires the core phases, and prints safe `DELIVERY_PHASE` rows
only **after** service stop. `DELIVERY_WINDOW` records the observed submission,
202 and commit wall-clock boundaries. Collector stop/Drop joins its reader and
releases its socket; the private fixture directory is removed by existing cleanup.
Telemetry is diagnostic evidence: required-stage/sequence checks catch observable
loss but cannot prove that no final unsent datagram was lost. No qualification
status is closed by a profile, even one with no detected loss.

### Covered phases and interpretation

| Rows | Meaning / limit |
| --- | --- |
| `session_spawn`, `session_open`, `dispatch_*`, `delivery_job`, `file_setup` | Parent scopes around session startup, exchange and job/setup work. Nested scopes overlap. |
| `layout_mutex_wait`, `layout_mutex_hold` | Emitted only when a real layout mutex is used. Absent in the serial nested measurement. |
| `allocation_prepare_ipc`, `allocation_receipt_ipc` | Child send→ack wall durations, including parent scheduling and writer work. |
| `allocation_prepare_owner`, `allocation_receipt_owner` | Parent Store call, including owner queue wait, SQL/validation, commit and reply. Pre-COMMIT time is **queue + SQL**, not an isolated queue measurement. |
| `*_prepare_before_commit` / `*_prepare_after_commit`, `*_receipt_before_commit` / `*_receipt_after_commit` | Actual SQLite owner callback brackets around `tx.commit`; no transfer barrier moved. Delta includes the first checkpoint's telemetry send overhead, not a pure kernel-fsync trace. |
| `allocation_create` | Child exclusive create/open, before syncing. Allocation ID links directory/payload/manifest work to receipt rows. |
| `allocation_object_sync`, `allocation_parent_sync`, `allocation_root_sync`, `allocation_postcheck` | Separate child filesystem synchronization and fresh identity/receipt-construction costs. |
| `allocation_transfer_attach`, `allocation_manifest_attach` | Parent receipt-set/normal-fact attachment Store calls. |
| `payload_copy`, `payload_verify`, `payload_publication`, `payload_phase_save_owner`, `payload_publish_intent_owner` | Parent child-exchange versus normal phase-save boundaries. Publication intent durability remains before publication. |
| `manifest_build`, `manifest_allocate`, `manifest_write`, `manifest_verify`, `manifest_publication`, `manifest_phase_save_owner`, `manifest_commit_owner` | Manifest construction, child phases and writer commitment. |

The analyzer reports per-stage count/total/max, COMMIT checkpoint brackets,
IPC-minus-owner duration, and span overlap with the post-202 window. These are
**overlapping scopes, not additive job latency**. IPC-minus-owner includes all
outside-Store work, not just socket syscalls. No phase is labelled inherent or
fixed until the captured values support it.

### Exact profiling commands

Use the same release profile, gate SQLite flags and isolated target directory as
the measurement, with a **matching qualification service and test harness**:

```sh
cargo build --manifest-path rust/Cargo.toml -p file-mover --release --features nfs-qualification
mkdir -p rust/validation
FILE_MOVER_TEST_EXECUTABLE="$PWD/rust/target/release/file-mover" FILE_MOVER_TEST_MEASUREMENT_VARIANT=candidate FILE_MOVER_TEST_DELIVERY_TIMINGS=1 cargo test --manifest-path rust/Cargo.toml -p file-mover --release --features nfs-qualification --test api destination_allocations::nested_two_file_delivery_latency -- --exact --ignored --nocapture --test-threads=1 > rust/validation/nested-delivery-phases.log 2>&1
python3 scripts/analyze-delivery-timings.py rust/validation/nested-delivery-phases.log > rust/validation/nested-delivery-summary.json
FILE_MOVER_TEST_EXECUTABLE="$PWD/rust/target/release/file-mover" FILE_MOVER_TEST_MEASUREMENT_VARIANT=candidate FILE_MOVER_TEST_DELIVERY_TIMINGS=0 cargo test --manifest-path rust/Cargo.toml -p file-mover --release --features nfs-qualification --test api destination_allocations::nested_two_file_delivery_latency -- --exact --ignored --nocapture --test-threads=1
```

If using CARGO_TARGET_DIR, substitute its matching release executable path.
Preserve the raw captured log and summary. Profile-off on the **same qualification
binary** checks diagnostic perturbation; compare with earlier production-profile
numbers cautiously. The old main has no new profiler; retain its profile-off
baseline. Do not enable ordinary diagnostic logging just for this measurement.

Portable analyzer tests cover COMMIT brackets, packet gaps/duplicates/caps,
unsafe schema/labels, missing phases/samples/windows and reversed timestamps.
Rust controls cover the private endpoint and production zero-state span. **Rust
execution and measured phase attribution are pending** (no Cargo here). This
commit adds instrumentation, not a guessed product optimization or a claim that
the ~978 ms regression is fixed. Use the measured dominant phases to select the
next ordering-preserving fix, then rerun alone and loaded comparisons and report
the residual. Both fresh SLES modes/review still apply; all release holds remain.


## Bounded chain batching after the commit profile (2026-12-15)

**Measured predecessor:** coordinator profile of `743c4000` (fmt `04060938`),
qualification release executable, same host. Post-202→Committed was
2886 / 3072 / 2831 ms with profiling and 2813 / 2835 / 2964 ms without it.
For sample 0, seven prepare owner calls cost 494 ms and seven receipt owner
calls 506 ms; seven object syncs cost 403 ms. Create/parent-sync/root-sync/
postcheck together cost about 2.5 ms. Layout preparation totalled 1228 ms over
two files (max 845 ms); file setup totalled 1361 ms (max 912 ms). Owner COMMIT
cost was about 70 ms. The ~1000 ms of prepare/receipt owner time explains the
previous +977.5 ms nested-job regression; telemetry overhead was negligible in
these samples. These are coordinator measurements, not runs performed here.

**Implementation of the requested batching:** before the first exclusive create,
one owner transaction prepares the complete bounded layout chain, including its
payload staging leaf. Parents are either already observed identities/modes or
explicit references to earlier Directory slots in the same chain. The writer
checks the canonical job/file/attempt graph, current instance, destination
binding/pin, cancellation and payload capacity. It allocates all IDs and commits
all permissions atomically. No predicted inode is stored.

The child still creates in parent-to-child order, syncing each object, its parent
and root, and checking fresh identities/modes/ancestry after every create. It
sends each positive outcome to the parent for validation and **memory-only**
buffering. The acknowledgement explicitly says `deferred=true`; it is not a
Receipted row or a copy/publication permit. This deliberately replaces the old
per-parent *durable receipt* barrier within this pre-authorized graph, as requested
by the coordinator after the profile. A dependent empty create uses the durable
chain permission plus the preceding synced parent identity. It cannot copy,
write a manifest or publish on a buffered acknowledgement.

After the final normal transfer/manifest receipt, one owner transaction validates
**every** member, resolves parent references against positive synced receipts,
writes full observations/receipts, and attaches all of them together with the
normal transfer Intent or manifest phase 1. Cancellation, capacity refusal, a
bad/missing receipt or SQL failure rolls back the whole resolution. Copy or
manifest writing is dispatched only after this commit is acknowledged. Applied
commit with lost reply has all normal facts; it never has a partial receipt set.

### Pending codec, recovery and limits

Schema remains 19; pending observations gain a strict canonical `P1;` envelope
containing the batch/slot/count, immutable permission fields, root/namespace
observations and known-parent or prior-slot reference. Only phase Prepared with
no receipt is valid. Startup validates the full contiguous group and canonical
job graph, then retains the interim `AllocationRecoveryRequired` refusal. Missing
members, modified parents/paths/counts, mixed phases/authors or partial resolution
refuse. Final receipt+attach atomically expands every observation to the existing
`O1;` format with its positive receipt and Attached phase. Older O1-only readers
refuse P1 before effects; this is a pending-descriptor extension, not a schema
migration or backward-readable pending journal.

A crash between prepare and attach leaves **the whole chain Prepared**, whether
zero, some or all names were created. Neither memory acknowledgements nor a
negative lookup authorize recovery, adoption or removal. R04-4 (#160) must retain
that fence when rebased and understand the group; it must not replay these plans
as independent O1 observations or treat an unresolved parent as an inode. The
interim no-release hold remains. No automatic cleanup/adoption is added.

A definitely untouched first member may retire the complete batch only under the
existing authenticated NoCreate rules: pre-syscall refusal, or exclusive EEXIST
on a positively observed non-NFS parent. NFS/unknown EEXIST remains uncertain.
After any successful member, a later NoCreate/collision preserves the complete
Prepared group, including its unattempted suffix. Sync EIO, timeout and reply
loss never authorize retirement.

Each chain has at most 16 objects and must fit the existing 64 KiB event bound.
The optimized cases are the first file's recording/staging/nested-parent/payload
chain, a later flat file's staging-directory/payload chain, singleton payload
restart, and singleton manifest staging. Later nested files, deeper/oversized
chains and guarded `--transfer-one` retain the per-object protocol. Already
Attached shared directories still use the existing authority snapshot and fresh
filesystem checks; presence alone does not grant ownership. No mutex, supervisor,
writer fairness, cancellation exclusion or protocol deadline is relaxed.

### Commit budget and controls

For the measured nested `sub/data` plus empty-file job:

| Durable setup boundary | Per-object predecessor | Batched chain |
| --- | ---: | ---: |
| Prepare intents | 7 commits | 3 commits (4/2/1 objects) |
| Positive receipts | 7 commits | folded into normal attach |
| Normal transfer/manifest attach | 3 commits | 3 combined commits |
| Total allocation + normal attach | **17** | **6** |

Thus there are two commits per chain, eleven fewer per nested job. These are
control-flow budgets checked against actual checkpoint counts by the ignored
end-to-end measurement, **not yet a measured latency improvement**. Copy/hash/
publication phase saves and the seven object fsyncs remain. The Store-only
microbenchmark separately counts owner commands (reads/holds included): the
four-object first-file setup is main-equivalent 6, original 14, snapshot-only 12,
chain 5. It asserts two actual chain COMMIT callbacks. It does not emulate main's
filesystem latency.

New Store tests cover whole-group prepare/attach, malformed last parent and
codec, cancellation/capacity/SQL rollback, missing/wrong receipts, both sides of
the attach COMMIT, exact NoCreate, later-file and manifest attachment, and manifest
rollback. New qualification API cuts kill the owned coordinator/child after batch
prepare, midway through creates/syncs, and around final attach; custody bytes,
absence of premature copy/publication, restart refusal or exact committed recovery
remain asserted. Additional later-file/manifest cuts cover their chains. The old
per-object crash matrix explicitly selects the qualification-only legacy path;
it remains fallback coverage, not evidence for the new path. Production never
reads that selector. No old assertion or 10-second acceptance bound is changed.

### Exact local checks and paired measurements

Use the gate SQLite flags, matching qualification service/test harness and an
isolated target directory. Build once; compare the same binary with legacy and
batched setup. Substitute the executable path if CARGO_TARGET_DIR differs.

```sh
cargo test --manifest-path rust/Cargo.toml -p mover-store destination_chain
cargo test --manifest-path rust/Cargo.toml -p mover-store delivery_setup_owner_turn_budget
cargo test --manifest-path rust/Cargo.toml -p mover-store --release allocation_writer_commands_per_file_benchmark -- --ignored --nocapture --test-threads=1
cargo build --manifest-path rust/Cargo.toml -p file-mover --release --features nfs-qualification
FILE_MOVER_TEST_EXECUTABLE="$PWD/rust/target/release/file-mover" cargo test --manifest-path rust/Cargo.toml -p file-mover --release --features nfs-qualification --test api destination_batched_chain_crash_cuts -- --nocapture --test-threads=1
FILE_MOVER_TEST_EXECUTABLE="$PWD/rust/target/release/file-mover" cargo test --manifest-path rust/Cargo.toml -p file-mover --release --features nfs-qualification --test api destination_later_file_and_manifest_chain_crashes -- --nocapture --test-threads=1
FILE_MOVER_TEST_EXECUTABLE="$PWD/rust/target/release/file-mover" FILE_MOVER_TEST_MEASUREMENT_VARIANT=candidate FILE_MOVER_TEST_DELIVERY_TIMINGS=1 FILE_MOVER_TEST_DELIVERY_LEGACY=1 cargo test --manifest-path rust/Cargo.toml -p file-mover --release --features nfs-qualification --test api destination_allocations::nested_two_file_delivery_latency -- --exact --ignored --nocapture --test-threads=1 > rust/validation/nested-legacy.log 2>&1
FILE_MOVER_TEST_EXECUTABLE="$PWD/rust/target/release/file-mover" FILE_MOVER_TEST_MEASUREMENT_VARIANT=candidate FILE_MOVER_TEST_DELIVERY_TIMINGS=1 FILE_MOVER_TEST_DELIVERY_LEGACY=0 cargo test --manifest-path rust/Cargo.toml -p file-mover --release --features nfs-qualification --test api destination_allocations::nested_two_file_delivery_latency -- --exact --ignored --nocapture --test-threads=1 > rust/validation/nested-chain.log 2>&1
python3 scripts/analyze-delivery-timings.py rust/validation/nested-legacy.log > rust/validation/nested-legacy-summary.json
python3 scripts/analyze-delivery-timings.py rust/validation/nested-chain.log > rust/validation/nested-chain-summary.json
```

Retain the `DELIVERY_COMMIT_BUDGET`, `NESTED_DELIVERY`, phase rows and summaries
from both runs. Follow with full API/TLS, sustained-load, startup/discovery
benchmarks and both fresh SLES modes. At the initial batching push, after latency
and Rust execution were pending; the coordinator results below supersede that
pending local-execution status. Portable analyzer tests pass. No release,
performance acceptance or trace status is closed by the implementation.


## Batched-chain local results at 60741a52 (2026-12-15)

Coordinator reported these same-host release results after two corrections:
`792787e` fixes ChildChain/module visibility (the batching push did not compile)
and applies cargo fmt; `60741a52` fixes the exclusive-NoCreate control to use its
own private 0700 scratch directory. The shared 1777 temporary directory correctly
failed custody validation; that control failed both locally and in CI before the
fixture fix. Neither correction is credited as a passed run of its predecessor.

| Local check | Result at corrected head |
| --- | --- |
| mover-store library | 176/176 passed |
| mover-fs library | 83/83 passed |
| TLS suite | 39/39 passed |
| READ_STARTUP writer validation, release | 16.71 s |
| Retry discovery, release | 591 ms |
| Three full API runs | In progress at this report; no result credited yet |

Nested two-file latency means, **six samples per executable**, release on the
same host (coordinator-provided means; individual samples were not supplied):

| Measurement | Actual main | Batched candidate | Difference |
| --- | ---: | ---: | ---: |
| Post-202 → Committed | 2166 ms | 2512 ms | +346 ms, +16.0% |
| Total submission → Committed | 3590 ms | 3764 ms | +174 ms, +4.8% |

The post-202 increment is down from the earlier +977.5 ms comparison to +346 ms,
about 65% less additional latency. Those are separate measurement batches, not
paired phase-level attribution. By subtraction, admission/claim averaged about
1424 ms on main and 1252 ms on the candidate in this batch; it is not the remaining
slow phase. Do not infer loaded acceptance from these alone measurements.

### Assessment of the residual

For this nested job, main has three corresponding normal attach commits (two
transfer Intents and one manifest attachment). The chain protocol has six:
three durable prepares plus three combined receipt/normal attaches. The old
per-object protocol had seventeen. All later normal phase commits are outside
this setup count. The three additional prepare commits are required **by this
protocol** to persist authority before creates; removing them without another
durable boundary would weaken the ordering. The final three commits persist
synced identities and normal authority before copy/manifest writing. Intermediate
receipt acknowledgements cannot substitute for either boundary.

Using the predecessor's roughly 70 ms/commit as a rough model gives about 210 ms
for those three extra commits, versus the observed 346 ms residual. That supports
a substantial durability cost but does **not** prove that all 346 ms is inherent:
current-head COMMIT brackets were not supplied, filesystem/queue spans can overlap,
and about 136 ms remains unassigned by that simple model. No cost exemption or
acceptance-bound change is proposed.

Recommendation: retain these two commits per supported chain and await the three
full API results, especially sustained retries and the unchanged nested 10 s
bound. Do not start another speculative protocol change for this residual. If a
loaded regression remains, use the existing current-head phase capture to separate
owner commit/queue time, object syncs and dispatch gaps before selecting another
fix. A further reduction in commit count would need a separate ordering/recovery
argument, rather than treating the observed +16% as permission to remove a barrier.

### Compile-check correction

The initial push's rustfmt parse check was not a compile check and missed the
ChildChain visibility error. Coordinator's correction and successful suites above
are the actual compilation/runtime evidence. At that push, Cargo/rustc were unavailable in
this worker workspace (superseded by the cross-compilation checks below). Future
Rust handoffs must have a real CI-equivalent compile
check for production **and** nfs-qualification, including test targets; parser-only
checks must not be presented as a substitute. This result-recording change is
documentation only and does not change Rust inputs or invalidate the ongoing API
runs. Both final SLES gate reports and independent review remain required.


## Qualification diagnostic regression after batching (2026-12-15)

Coordinator at `9a902f19`: production full API **188/188 three times** and CI
production passed. CI qualification and its local reproduction failed
`effect_diagnostics_preserve_uncertain_allocations_manifest_review_and_recovery`
on the first `staging_allocate` case. The expected native errno diagnostic was
missing, so these qualification runs are failures, not acceptance evidence.

Cause: batched creates still call the shared `allocation::create` → `exclusive`
→ `payload_io::native` fault wrapper. `staging_allocate` correctly injected EIO
**before** its create syscall. Earlier layout directories had already been
created and synced. The child then reported NoCreate for this untouched payload
member; `planned_no_create` rejected retirement of a partially created batch
with a generic error, masking the original `staging_allocate errno=5;` fact.
The fence was conservative, but its diagnostic regressed.

Correction: validate the exact current member/authorization first. With earlier
positive outcomes, retain the complete Prepared group and return successfully
from the NoCreate callback **without sending any retirement command**. The
filesystem caller then returns the original native failure through the existing
secret-safe diagnostic path. An untouched first member still uses the exact
writer retirement exchange. No error is converted to successful delivery, and
no receipt, adoption, deletion or new recovery permission is manufactured.

All fourteen faults in the existing table were checked against the managed
batched path; no new fault selector or fallback-only coverage replaces them:

| Table fault | Shared batched-path boundary |
| --- | --- |
| staging_allocate | exclusive payload open through payload_io::native; earlier-member NoCreate keeps the group and preserves the native error |
| staging_allocation_sync | payload object fsync through payload_io::native |
| staging_allocation_directory_sync | payload parent fsync through payload_io::native |
| manifest_allocate | exclusive manifest open through payload_io::native; untouched first-member NoCreate retains the existing retirement rule |
| manifest_allocation_sync | manifest object fsync through payload_io::native |
| manifest_staging_sync | manifest allocation parent fsync; also later manifest phase sync, both through payload_io::native |
| manifest_truncate / manifest_seek / manifest_write | existing post-attach manifest operations through payload_io::effect |
| manifest_writable / manifest_readonly | existing post-attach manifest opens/mode change through payload_io::native |
| manifest_file_sync / manifest_read / manifest_directory_sync | existing manifest sync/read/publication operations through payload_io::effect/native |

The API assertion now names the active fault when a native diagnostic is absent.
A focused child test asserts that an exact later-member NoCreate succeeds while
retaining the group and emits no retirement IPC; a wrong member still refuses.
The API table retains its errno text, privacy, review, preserved-custody and
restart-fence/recovery assertions. New execution results are recorded below;
coordinator's full qualification rerun remains required.


### Worker validation before the diagnostic-fix push

Installed the pinned **Rust 1.99.0** toolchain and cross compiler in the ARM64
worker; no project dependency or build input changed. With the gate's
LIBSQLITE3_FLAGS, `cargo test --workspace --locked --target
x86_64-unknown-linux-gnu --no-run` passed for production and again with
`--features file-mover/nfs-qualification`. Both builds include all library,
executable, API and TLS test targets. Workspace/all-target clippy with `-D warnings`
passed in both modes, as did pinned cargo fmt and both trace checks.

Using x86_64 user emulation, the delivery allocation protocol module passed
**10/10 in each mode**, including the new later-member NoCreate control. The
existing exclusive-NoCreate filesystem control passed **1/1 in each mode**.
An initial native ARM64 compile was blocked by existing x86_64-specific st_nlink
types; no unrelated architecture port was attempted. An initial emulated
filesystem-control invocation with QEMU's -L prefix failed opening its scratch
root (NOENT); explicit guest-loader/library paths preserving the worker's real
filesystem view passed instead. No product or test assertion was changed to
accommodate either environment mismatch.

These are **supplemental compile/unit checks**, not SLES qualification: the
cross linker/sysroot is Debian glibc 2.36, not cargo-libc/SLES glibc 2.22, and
runtime unit checks used emulation. The native qualification API fault-table run
and full SLES qualification suite remain pending coordinator/CI. In particular,
no pass of that fourteen-case end-to-end test is claimed from source inspection
or the focused unit control.
