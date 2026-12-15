# R04-4: guarded allocation reconciliation and pending inspection

Implementation authored; coordinator execution, fresh SLES gates and independent
review pending. This is not RC-06 closure or release/deployment authorization.
Schema 19 and the existing dependency graph are unchanged. Rebased onto main
`e104499c` after #159 merged; its original published head is retained as an
ancestry-only merge parent, so the branch can be pushed without force.

## Before READY

Full database/schema/sequence/identity/content validation still runs before any
filesystem recovery. Invalid last-row, cross-linked, unsupported or conflicting
journal facts refuse the whole startup. Removing the temporary *valid pending
journal* refusal does not remove any corruption checks.

After enrollment, current limits and InstanceGuard/old-worker exclusion, but
before readers, claim/delivery/observer workers and READY, the startup supervisor
runs one finite reconciliation pass. Each writer command returns at most 32
unresolved journal rows from three bounded 32-row phase-index ranges, using an
allocation-ID high-water mark.
Owning jobs are deduplicated across pages; neither retained job headers nor
Attached history are traversed to discover recovery work. Journal pages contain at most 64 pending units, keyed by
allocation ID; an O1 object is one unit, and a complete P1 batch is one unit
(up to 16 members, hence at most 1024 physical members per page). The three
phase-index ranges avoid scanning Attached history; batches never split pages.
With an empty pending journal the pass returns immediately. Pages release the
writer. A genuinely unfinished backlog still costs its pending descriptors,
positive direct-child inventories and supervised observations; this is not a
constant-time recovery promise.

Each affected job's complete pending set is read and validated before any create
for that job. A P1 group without positive ownership receipts is fenced as a unit
without filesystem traversal, even if every planned name appears absent. Planned
parent/child names are not observed identities or ownership. Other O1 pending
objects are observed read-only before continuation. Filesystem access runs in supervised, one-shot children (destination
continuation uses the ordinary supervised delivery session). Fresh InstanceGuard,
source enrollment, binding/pin, inherited custody, root/immediate parent/private
namespace identity and exact modes are checked, including named rechecks. The
stored epoch remains historical evidence, not a reusable worker capability. A
new current epoch/exclusion authenticates the continuation. Stop uses the original
lifecycle flag/deadline, and custody outlives actual child exit. No new protocol
or API deadline, listener, watchdog setting or unit change is introduced.

| Durable / observed state | This implementation |
| --- | --- |
| P1 Prepared batch; zero/some/all names present, including its own planned children | Decode/validate/count the complete group, retain every member and reservation, fence its job. No decomposition into guessed O1 parents, replay, adoption or deletion. Even all-absent P1 batches remain fenced; O1 local-absence continuation below does not apply to them. |
| O1 Prepared; trustworthy local absence; original scope/source unchanged | Repeat the original exclusive create, sync and receipt; preserve original allocation ID, authorization and descriptor. Apply current cancellation/deadline/size/capacity policy first. |
| O1 Prepared; object present (including an apparently empty owned directory) | Fence the job. Intent/name/UID never substitutes for a positive receipt. |
| Receipted; exact inode/owner/mode and required scope/source match | Resume normal atomic attachment. Directories may contain only positively receipted or normal-custody children. Mutable directory metadata is not inode identity. No source link/removal, copy, manifest write or publication occurs in the startup continuation. |
| Receipted; absent/replaced/changed/nonempty with unproven content | Fence the job; preserve rows, reservations and objects. |
| Retiring claim; reliably absent locally after actual old-worker exit | The producer leaf may now be missing/replaced: no source-observe/size/content check is required for metadata-only retirement. Root/parent/namespace authority and receipt remain required. Reopen/recheck, scan the private namespace for the positively receipted inode under another name, sync namespace/root and recheck absence. Only then retire metadata. No filesystem removal. |
| Retiring; same empty object still present, changed object, or observed renamed inode | Fence and preserve. The design permits a narrowly identity-checked empty rmdir, but R04-4 deliberately performs **no deletion**, following the coordinator's explicit “never delete/adopt” boundary. Operator acknowledgement/removal is R04-5. |
| Historical Prepared/Retiring; NFS negative lookup | Fence. Repeated lookup/fsync is not evidence of remote durable absence. No new target-visibility guarantee is asserted. |
| Receipted; positive matching NFS observation | Same positive proof/attachment checks, subject to the existing qualification-only NFS/root/binding boundary; no new production qualification. |
| Attached | Do not re-open completed producer names or require the historical inode to exist forever. Existing normal intent/removal/cleanup/discard receipts and replay semantics apply. |
| Missing row; foreign or legacy name | No reconstruction, adoption or deletion. Existing exclusive-create refusal remains. |

Creation that succeeds but loses sync/receipt stays Prepared and fences that job
on the next observation. A fully synced chain whose normal attach loses to
Cancelled or AdmissionFull now retains every positive receipt: resolve runs in
the outer transaction, with guard/promotion/normal-fact insert in a savepoint.
On those two policy refusals only the savepoint rolls back, then the outer
transaction commits Receipted O1 rows and returns the original refusal. SQL or
corrupt-state errors before COMMIT roll back the entire transaction. No copy or
manifest write permission is persisted on refusal. Success still has one
combined receipt/attach commit; no per-member owner round trips return. Recovery itself is crash-repeatable: its new receipts
use the original digest; source attachment is transactional, and destination
attachment uses the existing normal-fact transaction. A new pre-READY crash after
create but before receipt conservatively leaves uncertainty, never a guessed
receipt. SQL errors after effects preserve JOB-014 safe startup failure. Discovery
presence/header reads use the existing bounded pre-effect BUSY/LOCKED retry rule;
no retry budget interrupts an already blocked filesystem/Store call.

## Fences are effect gates, not diagnostics

Unresolved journal rows are the authoritative fence. The safe, fixed diagnostic
records allocation/job/class/phase and a path-free reason in the existing review
presentation (`delivery_requires_review` plus the last problem). It introduces no
schema vocabulary or new public response shape. Clearing that diagnostic cannot
clear the fence. Only normal attachment or proved metadata retirement can resolve
these rows here. The later operator acknowledgement protocol remains separate.

Claim dispatch and guarded single-transfer/delivery entry points check the job
and its fence in one writer command. Retry discovery/delivery selection, fresh
operator/admin retry, cancellation settlement, history clear, source cleanup,
manual deletion and superseded staging cleanup exclude unresolved allocations.
Read/status and already established whole-set 202 replay remain usable. Independent
jobs continue. Each allocation's fence propagates to its owning job's atomic
custody set; it is not a source/destination-root-wide or whole-daemon fence. The journal, byte reservations and all producer/held/foreign bytes
of a fenced job remain intact. Pending diagnostics are not transferred ownership.

Live destination setup can legitimately hold its own pending rows before normal
attachment. It keeps the existing scoped prepare/receipt protocol; a startup
cutoff prevents that ordinary protocol from continuing an old unresolved job.
Only the explicit pre-READY recovery session may reuse a validated old positive
receipt. There is no new hot-path per-file writer round trip, no priority-lane
change and no discovery cadence/budget change. A delivery failure with pending journal rows
goes directly to review (keeping its existing detailed problem) instead of waiting
for retries that the fence deliberately excludes. Successful reconciliation clears
only its own allocation review marker, not an unrelated I/O review. Existing #142/#159 sustained-load
and performance controls must still pass; no fresh performance result is claimed.

## Read-only inspection

Run as the non-root service user while the daemon and all old workers are stopped:

```sh
file-mover --inspect-allocations CONFIG.json --after 0 --limit 32
```

The default cursor is 0 and limit 32; limit is 1–64. Use `next_after` as the next
cursor until null (a full final page may require one empty page). Output lists
only pending allocation/job IDs, class, phase, file/attempt, root/relative paths,
and whether a positive receipt exists. P1 entries have kind Chain, codec P1,
member_count, members (slots, paths, known-parent identities or prior-slot
references), and last_allocation_id; page member_count/group_count distinguish
physical rows from units. The cursor is the last member ID. A cursor inside a
batch is refused, never rounded or used to return a partial batch. Once a full
batch resolves to O1 positive receipts, those independently typed receipts use
ordinary object entries. The output omits authorization/worker nonces,
binding/pin bytes, payload data and positive receipt object details. `fenced: true` means
that unresolved row prevents effects, not that filesystem ownership was proved.

This uses existing guarded offline SQLite inspection, full typed validation and
instance/worker exclusion, as `--check-state` does. “Read-only” refers to the
allocation/database inspection: existing local lock/lifetime bookkeeping still
applies. It opens no source/destination payload filesystem, dispatches no worker
and performs no reconciliation. It neither acknowledges retirement nor lifts a
fence. An active daemon excludes this offline command. No unguarded second writer
or online filesystem scanner is added.

## Controls and evidence to run

Authored store controls cover bounded phase-index paging/read-only snapshots,
skipped Attached history, malformed final rows, job-local actor gates and exact
replay, diagnostic clearing that cannot lift a fence, transactional source attach
rollback, cancellation and retained reservation/metadata across reopen. Production
API controls exercise offline CLI exclusion/paging, local Prepared absence and
matching receipt restart with immutable descriptors, and missing/replaced/mode/
nonempty/source-changed/unreceipted refusal with independent job progress. Current
cancel/deadline/expected-size/byte policy controls require no create on refusal.

Existing qualification claim and 48 destination crash cells now require positive
local recovery for absent Prepared or matching Receipted objects, and a per-job
fence for unreceipted creations. Foreign/symlink/displaced-parent/EIO controls still
preserve all original bytes. Cold-create interruption also covers before create and the original claim
created/synced boundaries, preserving the original Prepared row without fabricating
a receipt. Live Release negative lookup still must retain the
exact Retiring row; only a later excluded cold start can prove local absence.
None of these authored controls is an executed target-visibility/RPC death cell.

Use the coordinator's gate SQLite environment and namespace. Build the exact
service executable separately for each feature profile (do not share concurrent
worktree target directories):

```sh
cargo test --manifest-path rust/Cargo.toml -p mover-store --lib allocation -- --nocapture
cargo test --manifest-path rust/Cargo.toml -p file-mover --lib allocation_recovery -- --nocapture
cargo build --manifest-path rust/Cargo.toml -p file-mover
FILE_MOVER_TEST_EXECUTABLE="$PWD/rust/target/debug/file-mover" cargo test --manifest-path rust/Cargo.toml -p file-mover --test api allocation -- --nocapture
cargo build --manifest-path rust/Cargo.toml -p file-mover --features nfs-qualification
FILE_MOVER_TEST_EXECUTABLE="$PWD/rust/target/debug/file-mover" cargo test --manifest-path rust/Cargo.toml -p file-mover --features nfs-qualification --test api allocation -- --nocapture
```

Then fmt/clippy, full store/fs/API/TLS, the existing current-startup corrupted-last-
job controls, migration/predecessor refusal, both fresh SLES gate modes and
independent review. Re-run release READ_STARTUP and retry-discovery/scope/accept
measurements and sustained load as documented in
[DURABLE-DELIVERY-ALLOCATION.md](DURABLE-DELIVERY-ALLOCATION.md#coordinator-commands-and-performance-obligations).
Worker checks: both portable trace checks pass; a Python SQLite smoke check
prepared/executed the three-index pending page and scoped diagnostic cleanup.
The available rustfmt parsed changed Rust files; this is not compilation.
Those initial authoring checks were not compilation or execution evidence.
The rebase's pinned-toolchain compile/unit checks are recorded below and do not
qualify the coordinator's native SLES/runtime/target cases.

## Release and remaining work

On merge of this reviewed/validated R04-4 implementation, the interim
**R04-2→R04-4 whole-daemon pending-allocation/no-release implementation hold** is
superseded by the per-job gates above. This is conditional on completion/review,
not permission to release this branch. All eight FR gates stay Open, RC-06 stays
Missing, and separate release/deployment authorization remains mandatory. R04-5
operator-acknowledged retirement and R04-6 exact-artifact four-class/target evidence
are still outstanding. No automatic unknown-content deletion/adoption, repair,
real-state migration, production NFS/source deletion or target qualification is
added by this slice.


## Post-#159 review corrections and controls (2026-12-15)

- Refused transfer and manifest chain attaches preserve Receipted rows across
  reopen while normal facts remain absent/phase 0. Cancel-during-chain,
  AdmissionFull, SQL rollback, corrupt/missing receipts and both COMMIT sides
  remain distinct controls; success keeps two total commits per chain.
- P1 decode/count/graph validation cross-checks each stored member against its
  complete contiguous group; inspection reads each group indivisibly. It counts groups, resumes at the last member, refuses mid-group
  cursors and detects count/missing-member/partial-phase/nonpositive-batch corruption. Mixed
  P1/O1 paging must neither duplicate nor skip a member.
- Batched create/sync crash cells now require whole-group metadata inspection,
  per-job fencing and an independent handoff. Own Prepared children do not make
  the database corrupt, do not require an empty-child inventory, and never become
  positive ownership evidence. Legacy O1 crash cells retain their separate safe
  absence/positive-receipt continuation expectations. Claim attach-before-COMMIT
  remains unreceipted after #159's fused transaction and is correctly fenced.
- Retiring claim controls vary missing/replaced producer leaves and
  absent/present/renamed areas. Only reliable excluded local absence can retire
  metadata; a present or renamed inode remains fenced and untouched. The source
  observation is still mandatory for O1 Prepared/Receipted claim continuation.
- Recovery retains the historical worker epoch. NoCreate's strict authorization
  equality may refuse a recovered descriptor; that remains deliberate, and NFS
  Prepared replay stays forbidden. No new warm-path writer command, discovery
  schedule or API deadline is introduced.

Coordinator commands remain those above, followed by the full production and
qualification API suites, store/fs/TLS and the READ_STARTUP/discovery/sustained
benchmarks. In addition, run these focused Store controls:

```sh
cargo test --manifest-path rust/Cargo.toml -p mover-store --lib cancel_during_chain
cargo test --manifest-path rust/Cargo.toml -p mover-store --lib cancelled_manifest_chain
cargo test --manifest-path rust/Cargo.toml -p mover-store --lib prepared_chain
cargo test --manifest-path rust/Cargo.toml -p file-mover --test api retiring_claim_metadata
```

Worker checks on the rebased implementation (supplemental, not qualification):

- Pinned Rust 1.99.0, x86_64 target and gate LIBSQLITE3_FLAGS: all workspace
  library/executable/API/TLS test targets compile with --no-run in production
  and nfs-qualification. Workspace/all-target clippy with -D warnings passes in
  both modes; pinned cargo fmt, added-Rust-line <=100 check, diff whitespace and
  both trace checks pass.
- Under x86_64 user emulation: Store allocation controls **54 passed, 3 ignored**;
  file-mover allocation/recovery controls **12/12 in each mode**. This includes
  refused-chain receipts, paging/count/cursor/corrupt-group controls, the restored
  claim COMMIT expectations and the four-command claim and two-COMMIT chain budget controls.
- The initial broad emulated Store run was **183 passed / 4 failed / 6 ignored**,
  not a full pass. Two tests still expected global Store-open refusal; they were
  corrected to assert unchanged journal facts and the authoritative per-job
  effect fence, and pass in the focused rerun. The other two self-exec subprocess
  tests (abrupt_exit_recovers_committed_work_from_uncheckpointed_wal and
  separate_process_reopens_committed_acceptance) cannot execute their child
  binary through this emulator setup. They are unchanged and require native
  execution. A first corruption-control attempt also hit SQLite's phase/receipt
  CHECK before the validator; the fixture now supplies a non-null receipt,
  producing SQLite-legal but semantically mixed P1 phases, and the refusal test
  passes. No database constraint or runtime assertion was relaxed.

The cross compiler uses a Debian glibc 2.36 sysroot, not the SLES/cargo-libc
2.22 runtime, and unit execution is emulated. Native API fault cells (including
Retiring-source and real batched-create cuts), full store/fs/TLS suites, actual
SLES gates, performance and independent review remain coordinator/CI work. No
full-suite, target qualification, release gate or performance result is credited
from source inspection, these cross builds or the focused emulated controls.

### Qualification crash-cell correction after e6b772ee

Coordinator results at e6b772ee: Store **188/188**, filesystem **83/83**, TLS
**39/39**, production API **194/194 twice**, retry discovery **555 ms**; nested
post-202 latency was about **2.3 s** on both main and candidate. The qualification
crash matrix failed deterministically. These production passes do not supersede
that failed qualification result.

A disposable native reproduction identified two recovery plumbing defects:

- Cell summaries were printed **after** each cell. The last summary named
  `directory/prepare_before_commit`, but that rowless cell had passed. The next
  `directory/prepare_after_commit` cell failed: shared destination custody
  intentionally carries no per-job authorization. Recovery incorrectly tried to
  obtain it from that lock. It now sends the current durable job binding and
  pinned observation explicitly; the child still verifies the live marker,
  inherited custody and exact journal authorization before an observation/effect.
- After that fix, the first `.staging` recovery failed because the producer
  filename validator rejects reserved service paths. Journal traversal now uses
  the canonical allocation descriptor grammar, no-follow directory opens, owned
  ancestors and same-device checks. Escape, empty/dot component and symlink
  controls preserve refusal. No producer path rule was changed.

The matrix now prints a cell-begin record before work, so a timeout identifies
its actual boundary. Prepared objects that are present without receipts still
remain fenced; neither correction adopts or removes an object.

Discovery also no longer scans retained job headers when any pending row exists.
It keysets unresolved allocation IDs through three bounded phase-index ranges,
returns at most 32 rows per owner command, and reconciles each owning job once.
The empty-journal checks explicitly select the phase index. A SQLite VM-step
control seeds **100,000 Attached rows plus 75 pending rows**: pending pages remain
bounded and an empty-pending query does not traverse Attached history.

The coordinator's alternating same-host READ_STARTUP release comparison found
**no startup regression**: main **16.96 / 16.78 s**, candidate **17.12 / 16.78 s**
(about **+0.5%** in the means). The earlier **18.69 s** single result was noise;
this item is closed as an investigation, not a release gate. READ_STARTUP times
Store::open, not pre-READY daemon reconciliation. No performance bound,
corruption validation, crash deadline or release/trace status is relaxed.

Worker verification of this correction (supplemental):

- The unchanged 48-cell qualification API matrix failed before the fix and now
  passes: **48/48 cells**, final-source rerun **60.60 s**, with the original
  **15 s** commitment bound. A preceding diagnostic run also passed all cells.
  This was a disposable native ARM64 reproduction using pinned Rust 1.99.0 and
  gate SQLite flags, with two local-only st_nlink width casts needed to build
  this x86-oriented tree. Those casts and temporary diagnostic logging are not
  committed; the final rerun used ordinary fixture output handling.
- x86_64 cross-compiled workspace test targets compile with --no-run in both
  production and nfs-qualification; all-target clippy -D warnings passes in both.
  Pinned cargo fmt, added-line <=100, whitespace and both trace checks pass.
- Focused x86_64 emulated Store allocation controls: **55 passed, 3 ignored**;
  reserved-layout/escape/symlink filesystem control: **1/1**. The new 100,000-row
  query-cost control is included in the Store count. Ignored benchmarks were not
  credited as executed.

These checks do not qualify the SLES artifact, native WSL load or startup cost.
Coordinator/CI reruns of qualification API remain required. The same-host startup
comparison above resolves the suspected performance regression; all existing
release gates and trace classifications stay open.

### Coordinator crash-cell rerun and unresolved loaded stop failure

At **06d0b442**, the coordinator reports the destination crash cells passing,
production API **194/194 twice**, and CI green in both build modes. In a local
full parallel qualification suite,
`allocation_recovery::retiring_claim_metadata_does_not_require_the_original_source_to_still_exist`
failed at its post-restart `f.stop()` (support/allocation_recovery.rs:401): the
service exited unsuccessfully. The same test passed **3/3 alone**. The full local
qualification run therefore is not recorded as a pass. No run ID, failed
source/area combination, exit status or stderr excerpt was supplied in the
reported observation.

This test already calls the shared API `Fixture::stop`, whose failure-only
`stop_diagnostics::failure` reports requested INT/TERM, observed code/signal/core
flag and bounded sanitized stderr. It reads nonblockingly (at most 64 KiB), keeps
an 8 KiB tail and emits at most 4 KiB of fixed diagnostic vocabulary; inherited
stderr cannot cause an EOF wait. The helper is the same one used for the earlier
[#159 signal-stop observation](TEST-FLAKE-ANALYSIS.md#2026-12-15-destination-sync-failure-fixture-non-zero-signal-stop-under-load).
No additional diagnostic code is needed. Its three existing controls pass in a
supplemental x86_64 emulated rerun; this does not reproduce the loaded failure.

The test's cancelled/Retiring job may retain an allocation fence, but that fence
alone does not request a lifecycle failure. Reconciliation completes before
readiness; on a healthy requested stop the expected exit remains **0**. A distinct
recorded lifecycle failure or worker panic can still make drain return an error,
and a signal termination is another possible observed outcome. Source inspection
and the abbreviated report do not attribute which occurred. Record this as a
**known, unresolved load-only stop-exit flake**, not harmless timing noise or an
accepted non-zero exit. Preserve the complete diagnostic panic if it recurs.
Product behavior, the success assertion and the five-second stop bound are
unchanged; no release/trace status is closed by the isolated passes or green CI.
