# R04-4: guarded allocation reconciliation and pending inspection

Implementation authored; coordinator execution, fresh SLES gates and independent
review pending. This is not RC-06 closure or release/deployment authorization.
Schema 19 and the existing dependency graph are unchanged. The parent is #159.

## Before READY

Full database/schema/sequence/identity/content validation still runs before any
filesystem recovery. Invalid last-row, cross-linked, unsupported or conflicting
journal facts refuse the whole startup. Removing the temporary *valid pending
journal* refusal does not remove any corruption checks.

After enrollment, current limits and InstanceGuard/old-worker exclusion, but
before readers, claim/delivery/observer workers and READY, the startup supervisor
runs one finite reconciliation pass. It visits at most 32 retained job headers
per writer command. Journal pages contain at most 64 pending rows, keyed by
allocation ID; the three phase-index ranges avoid scanning Attached history.
With an empty pending journal the pass returns immediately. Pages release the
writer. A genuinely unfinished backlog still costs its pending descriptors,
positive direct-child inventories and supervised observations; this is not a
constant-time recovery promise.

Each affected job's complete pending set is observed read-only before any create
for that job. Filesystem access runs in supervised, one-shot children (destination
continuation uses the ordinary supervised delivery session). Fresh InstanceGuard,
source enrollment, binding/pin, inherited custody, root/immediate parent/private
namespace identity and exact modes are checked, including named rechecks. The
stored epoch remains historical evidence, not a reusable worker capability. A
new current epoch/exclusion authenticates the continuation. Stop uses the original
lifecycle flag/deadline, and custody outlives actual child exit. No new protocol
or API deadline, listener, watchdog setting or unit change is introduced.

| Durable / observed state | This implementation |
| --- | --- |
| Prepared; trustworthy local absence; original scope/source unchanged | Repeat the original exclusive create, sync and receipt; preserve original allocation ID, authorization and descriptor. Apply current cancellation/deadline/size/capacity policy first. |
| Prepared; object present (including an apparently empty owned directory) | Fence the job. Intent/name/UID never substitutes for a positive receipt. |
| Receipted; exact inode/owner/mode and required scope/source match | Resume normal atomic attachment. Directories may contain only positively receipted or normal-custody children. Mutable directory metadata is not inode identity. No source link/removal, copy, manifest write or publication occurs in the startup continuation. |
| Receipted; absent/replaced/changed/nonempty with unproven content | Fence the job; preserve rows, reservations and objects. |
| Retiring claim; reliably absent locally after actual old-worker exit | Reopen/recheck, scan the private namespace for the positively receipted inode under another name, sync namespace/root and recheck absence. Only then retire metadata. No filesystem removal. |
| Retiring; same empty object still present, changed object, or observed renamed inode | Fence and preserve. The design permits a narrowly identity-checked empty rmdir, but R04-4 deliberately performs **no deletion**, following the coordinator's explicit “never delete/adopt” boundary. Operator acknowledgement/removal is R04-5. |
| Historical Prepared/Retiring; NFS negative lookup | Fence. Repeated lookup/fsync is not evidence of remote durable absence. No new target-visibility guarantee is asserted. |
| Receipted; positive matching NFS observation | Same positive proof/attachment checks, subject to the existing qualification-only NFS/root/binding boundary; no new production qualification. |
| Attached | Do not re-open completed producer names or require the historical inode to exist forever. Existing normal intent/removal/cleanup/discard receipts and replay semantics apply. |
| Missing row; foreign or legacy name | No reconstruction, adoption or deletion. Existing exclusive-create refusal remains. |

Creation that succeeds but loses sync/receipt stays Prepared and fences that job
on the next observation. Recovery itself is crash-repeatable: its new receipts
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
and whether a positive receipt exists. It omits authorization/worker nonces,
binding/pin bytes, payload data and receipt object details. `fenced: true` means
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
Cargo is unavailable to the worker; no Rust execution or qualification is claimed.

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
