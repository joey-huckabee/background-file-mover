# Durable allocation ordering (R04 / RC-06)

Design only, based on main after #150. Implementation requires user sign-off.
RC-06 remains Missing; all release gates remain open. No migration, file effect,
cleanup/adoption command, target qualification or deployment is authorized here.

## Current order and evidence

[claim_file](../rust/crates/file-mover/src/claim_worker.rs) observes source/root,
parent and private-namespace identity and modes, checks source size/capacity and
(timer path) fresh retry eligibility, then sends `Assignment::Allocate`.
[allocate_claim](../rust/crates/mover-fs/src/lib.rs) re-observes those facts,
exclusively creates `.file-mover/<job>-<index>`, opens/syncs the area and syncs
namespace/root. Its reply supplies the new area's identity. Only then does the
writer execute `begin_claim` or `begin_claim_admitted`, persisting that identity
in `claims`. The actual link/remove claim effects require the unfinished claim
intent afterward; this design does not weaken that boundary.

`ClaimIntent.area` means namespace identity during observation and allocated
area identity after allocation. Moving `begin_claim(observed)` earlier would
persist the wrong authority: that is not a safe reorder. Claim validation also
requires the existing `<job>-<index>` private name; preserve legacy encodings.

The timer path can reject admission after Allocate (deadline/cancel intervened).
Its current `Release` removes only the exact returned, still-empty area with
`rmdir` and directory sync. A lost reply or failure preserves the allocation.
It does not justify removal of an area rediscovered by name after restart.

| Boundary | Durable state / possible filesystem state | Current consequence |
| --- | --- | --- |
| After observation, before Allocate | No claim row; no new area | Observation may be repeated after fresh guards/admission. |
| During mkdir/open/sync | No claim row; absent, present or uncertain new area | Crash/withheld reply can leave an orphan; existing-name allocation refuses. |
| Reply received, before writer commit | Area exists, identity only in process memory | Same orphan gap on coordinator/host death. |
| Writer commit applied, acknowledgement lost | A claim row may exist | Re-read authoritatively before any further effects; do not infer rollback from a timeout. |
| After committed claim intent | Typed claim with area/source identities | Existing claim reconciliation/receipts apply; still no blind source reopening. |

The other three RC-06 classes need the same audit:
[prepare_transfer_file / allocate](../rust/crates/mover-fs/src/transfer.rs) create
recording/layout directories and exclusive `<attempt>.part` payload staging before
saving their complete transfer facts. [Manifest preparation](../rust/crates/mover-fs/src/manifest.rs)
has staging creation/publication boundaries too. `pin_destination` already records
binding/observation before destination effects; that pin authorizes a scope, not
ownership of each new inode. R04 must cover recording directory, payload staging
and manifest staging, not declare victory after only the claim mkdir change.

![Current gap and proposed two-phase allocation](diagrams/durable-allocation-sequence.svg)

## Options and recommendation

| Option | Benefit | Safety / remaining cost |
| --- | --- | --- |
| Keep creation-first; add orphan inventory only | Smallest change; better diagnosis | Does not satisfy durable pre-effect allocation ordering. Report-only inventory cannot prove custody. |
| Persist normal claim/transfer intent using a guessed area identity | Appears to remove gap | Reject: guessed identity or namespace-as-area grants incorrect authority. |
| Durable allocation intent, then exclusive create, then identity receipt | Names intended scope before any create; retains typed post-create ownership | Recommended. More writer transactions and explicit recovery state. Unreceipted existing objects still require refusal, not name-based adoption. |
| Add filesystem provenance marker and automatic adoption | Could recover some pre-receipt crashes without operator intervention | Separate design/approval: marker-write has its own crash gap, cannot atomically commit with SQLite, and copied/foreign markers are not inode authority. No automatic adoption in this recommendation. |

Recommend a separate allocation journal, committed before each exclusive object
creation and promoted with the normal custody intent only after a validated,
durable identity receipt. For an object present after a crash without a receipt,
report the exact unresolved allocation and fence its job/scope. Never delete or
adopt it automatically, even if empty, service-owned, plausibly named or accompanied
by an intent. A database intent proves an authorized attempt, not which inode won.

This deliberately does not promise automatic completion of every allocation crash.
The new gap is explicitly tracked and refuses before payload effects. User approval
must accept that conservative outcome; if RC-06 requires automatic adoption of such
objects, return for a stronger provenance design rather than count refusal as adoption.

## Proposed schema and writer operations

Implementation baseline is schema 18. R04-1 introduces schema 19; see the
[foundation and validation record](DURABLE-ALLOCATION-SCHEMA.md). Later allocation
writers/recovery remain separate increments. Add these tables in an explicit guarded
offline 18-to-19 migration and fresh-state creation; normal startup must not silently
migrate. Preserve existing claims, reservations, transfer/manifest receipts and bytes.

```sql
CREATE TABLE allocation_sequence (
    singleton INTEGER PRIMARY KEY CHECK(singleton = 1),
    next_id INTEGER NOT NULL CHECK(next_id > 0)
);
CREATE TABLE allocation_intents (
    allocation_id INTEGER PRIMARY KEY CHECK(allocation_id > 0),
    job_id INTEGER NOT NULL REFERENCES jobs(job_id),
    kind INTEGER NOT NULL CHECK(kind BETWEEN 0 AND 3),
    file_index INTEGER NOT NULL CHECK(file_index BETWEEN -1 AND 255),
    attempt INTEGER NOT NULL CHECK(attempt >= 0),
    root_path TEXT NOT NULL,
    relative_path TEXT NOT NULL,
    authorization TEXT NOT NULL,
    observation TEXT NOT NULL,
    phase INTEGER NOT NULL CHECK(phase BETWEEN 0 AND 3),
    receipt TEXT,
    UNIQUE(job_id, kind, file_index, attempt, relative_path),
    CHECK((phase = 0 AND receipt IS NULL) OR (phase IN (1, 2, 3) AND receipt IS NOT NULL))
);
CREATE INDEX allocation_pending ON allocation_intents(phase, allocation_id);
```

`kind`: 0 claim-private, 1 recording/layout directory, 2 payload staging,
3 manifest staging. `file_index=-1` is job-wide recording/layout/manifest scope;
claims/payloads require a real index. `attempt=0` is non-attempt directory scope;
payload/manifest attempts use the existing positive attempt identity. Typed
validation enforces these combinations, canonical paths, job membership and exact
normal naming rules. No arbitrary absolute path in a journal row authorizes access.

`authorization` is the versioned existing source/destination binding plus instance/
worker epoch and scope-pin reference. `observation` is a new versioned typed
allocation descriptor: object kind, exclusive-create mode, expected root/parent/
namespace identities and modes, intended relative name, and (claim) source identity,
size and current size-policy admission context. `receipt` contains the same command
identity plus every newly created object's actual identity/mode and sync outcome.
Reuse current typed identity encodings; reject unknown descriptor versions/fields.
Do not overload `ClaimIntent.area` or change legacy claim/manifest wire encodings.
All SQLite schema/row validators must verify descriptors and cross-table linkage.

Phase 0 = Prepared, 1 = Receipted, 2 = Attached, 3 = Retiring. A positive create/sync receipt is
committed as Receipted before effects can use the inode. Attachment atomically writes
(or checks identical) the normal `claims`/transfer/manifest fact and marks Attached.
Attached rows are historical allocation evidence linked until safe history clear,
not a requirement that every allocated object exist forever. Normal source cleanup
can legitimately remove the claim folder (`mover-fs/src/lib.rs`), and manual
destination discard (`mover-fs/src/destination_discard.rs`) can remove staging.
Startup must interpret Attached through the existing job/effect/removal receipts
and recovery rules: legitimate, durably recorded removal is not corruption and
must not recreate an object. Unexpected absence before required custody/removal
facts still refuses. No automatic journal expiry is introduced.
Allocation IDs advance in the preparation transaction and are never reused after
commit, even after history clear. A retry of the same logical allocation returns
its existing row, not another attempt or another path. Conflicting input refuses.

Writer operations:

1. `prepare_allocation`: recheck job/cancellation, scope pin, current capacity and
   fresh timer admission inside one writer transaction; persist descriptor and next
   ID, commit. No worker dispatch until actual writer completion is known.
2. `record_allocation_receipt`: require exact Prepared descriptor and authenticated
   worker assignment/epoch; compare all receipt fields, identities and modes; commit.
3. `attach_allocation`: revalidate current policy/admission, atomically install the
   normal custody intent and mark Attached. A timer deadline or cancellation does
   not erase an already-existing allocation or permit subsequent source removal.
4. `begin_allocation_retirement`: for the one allowed Release path (a Receipted,
   identity-proven empty claim area refused at attach), commit Retiring with its
   unchanged receipt before dispatching identity-checked `rmdir`. Cancellation,
   capacity accounting and worker exclusion retain the row until removal settles.
   `finish_allocation_retirement` removes the row only after verified durable
   absence and actual worker exit; sequence IDs remain consumed. Unknown commit
   outcomes require authoritative re-read, never a guessed rollback.
5. Read-only paged inspection exposes pending/uncertain allocations. Clear/cancel
   settlement, capacity accounting and retry discovery include unresolved allocations;
   a cancelled job cannot be declared safely clearable while allocation effects may
   still run. Keep the reservation ledger invariant from #142/#144.

For multi-component recording/layout creation, journal each exclusive mkdir in
parent-to-child order; record each receipt before creating a dependent child. Verify
pre-existing shared/provisioned directories under their existing authority rules;
they are not newly owned merely because a journal lists them. File staging keeps
O_EXCL/NOFOLLOW and no-clobber publication. Account for this extra writer traffic in
sustained-load tests; do not replace it with unbounded command batches.

Old populated schema 18 migration creates an empty journal: existing recorded
custody remains valid, but an old orphan gains no journal or ownership retroactively.
Incompatible old binaries must refuse schema 19. Backup/apply interruption, safe
rollback limitations and both writer/read-store schema checks need their own tests;
no restore of stale state over active custody. Exact migration operator instructions
are an implementation deliverable, not authorization to convert real state.

## Recovery and refusal before effect

Always acquire existing InstanceGuard/worker exclusion and binding guards first.
Store validation and paged, supervised filesystem reconciliation finish before READY
for affected startup scope. Reuse the original shutdown deadline; waiting for old
children never releases custody early. No new protocol deadline is proposed.

| Journal / observed object | Allowed recovery |
| --- | --- |
| No row, name absent | Normal fresh preparation after all existing admission checks. |
| No row, name present | Legacy/foreign orphan report and conservative refusal; no adoption or unlink. |
| Prepared, name absent | After old worker actual exit and fresh guards, repeat the same exclusive create. If prior remote effects are uncertain, absence alone is not proof: retain fence until existing target visibility guarantees establish absence, otherwise refuse. |
| Prepared, name present, no receipt | Uncertain ownership: report and refuse that allocation before any link/copy/remove/publication. Intent, UID, name and apparent emptiness do not prove identity. |
| Receipted, matching object | Revalidate complete root/parent/object/source authority; attach idempotently if current admission permits, then use existing recovery. |
| Receipted, object absent/changed/extra content | Refuse and preserve; do not manufacture a replacement under an old receipt. |
| Attached, matching normal intent | Existing claim/transfer/manifest recovery and replay, without re-opening completed producer paths. Consult current phase and durable removal facts; later legitimate claim-folder cleanup or destination discard is not startup corruption. |
| Retiring, object absent | Re-establish guarded, durable absence and old-worker exit, then retire the row idempotently. The same remote-visibility caveat applies; an untrustworthy negative lookup does not suffice. |
| Retiring, identical empty claim area | Revalidate receipt, root/parent/object identity and exclusion; repeat only identity-checked `rmdir` and required sync, then retire. |
| Retiring, changed/nonempty/uncertain object | Refuse and preserve; never recursively remove, adopt or replace. |
| Invalid/cross-linked/unsupported row or conflicting receipt | Corrupt/unsupported-state refusal before READY and effects; no repair-by-deletion. |

A receipt is durable ownership evidence only within the existing protected local
state, provisioned roots, identity and NFS authority assumptions. It does not solve
stale/copied database fencing or reboot inode reuse; R03/R05/R07 remain prerequisites.
The only permitted automatic allocation retirement is that Receipted, identity-
proven empty claim area. Commit **Retiring before rmdir**; a crash between removal
and row retirement must recover through Retiring, not the Receipted+absent refusal.
Sync/visibility uncertainty preserves Retiring and its capacity fence. A timeout
never proves removal or actual child exit. Never remove unreceipted objects or
unknown/nonempty content; cancellation cannot erase uncertain evidence.

If exclusive create succeeds but an object/parent/root fsync returns EIO (or a
sync result is lost), no positive allocation receipt may be recorded: stay Prepared,
preserve the object and fence the allocation. Report create/sync uncertainty;
neither apparent existence nor apparent emptiness authorizes retry/adoption/Release.
The same rule applies to each allocation class and intermediate mkdir. If later
retirement rmdir succeeds but its sync fails, stay Retiring until durable absence
can be established under the target guarantees; otherwise continue refusing.

Proof obligations before claiming the design implemented:

- Durable writer commit precedes every allocation assignment; assignment cannot be
  issued on timeout/unknown commit. A read hint or read-pool lookup never authorizes it.
- Revalidate scope/modes/source and writer admission after observation and at attach;
  cancellation/deadlines cannot turn an allocation into permission for source removal.
- No claim LINK/REMOVE, payload copy, manifest write/publication or cleanup can use
  a merely Prepared row. Normal durable intent and fresh authority remain mandatory.
- Full restart validation catches the last malformed row, missing receipt/linkage,
  duplicate scope, forged parent, wrong kind/index/attempt and sequence rollback.
- Operator actions remain serialized on the writer; replay exclusion remains against
  same-job removal only. No delivery-wide lost-reply replay block is introduced.

## Test and evidence matrix

Run each row for all four allocation classes and each relevant nested-create step;
local deterministic faults first, then the required two NFS layouts on the exact
qualified artifact when approved. Record which cells are unavailable, not passed.

| Cut / fault | Required restart and replay assertions |
| --- | --- |
| Before preparation commit; failed/rolled-back commit | No create assignment, no object or claim effects; clean retry preserves IDs/sequence rules. |
| Commit applied / acknowledgement withheld | Resolve on writer, never double-allocate; a blind retry cannot bypass the journal. |
| After Prepared, before create | Same descriptor; no second writer/worker; safe absent recovery or explicit target-visibility refusal. |
| Create syscall pending/applied, reply withheld; death after mkdir/open but before any sync | Prepared remains; present/uncertain object fenced; producer originals unchanged. |
| Create succeeds, any object/parent/root fsync fails EIO or its result is lost | Prepared remains fenced; no positive receipt, attach, Release or custody effect; object/source preserved. |
| After object/parent sync, before receipt; reply corrupt/lost | Unreceipted existing object preserved/refused, never guessed ownership. |
| Receipt transaction interrupted/applied-withheld | Either Prepared refusal or identical Receipted recovery; no mixed cross-table permission. |
| After receipt, before/during attach commit | Reconcile identical receipt and intent; no effect until attach durability known. |
| After attach, each existing LINK/copy/verify/publication/receipt cut | Existing custody/replay and no-clobber tests still hold; 202 only after full custody validation. |
| Release: before/during Retiring commit; commit applied/ack lost | No rmdir before known Retiring commit; authoritative re-read chooses Receipted or Retiring, never guesses. |
| Release: rmdir pending/applied-withheld; after rmdir before sync/row retirement | Retiring survives; matching empty area may repeat rmdir, reliable durable absence may retire; uncertain visibility/sync stays fenced. |
| Release: retirement transaction rollback/applied-withheld; restart/replay | Idempotent completion after actual child exit; IDs never reused; no permanently fenced normal absent-object path solely from a lost retirement acknowledgement. |
| Attached object legitimately removed by source cleanup/manual discard | Startup honors existing durable removal facts and job phase, does not flag historical allocation as corruption or reconstruct removed data. |
| History clear of eligible Attached rows; forced rollback after child deletes | Journal/normal linkage clears in the same transaction, rollback restores all facts and consumed sequence persists; Prepared/Receipted/Retiring uncertainty blocks clear. |
| Cancel/deadline/size-policy change at every boundary | Writer ordering, safe pending settlement, no new source removal; same UUID/paths preserved. |
| Foreign directory/file/symlink, wrong modes, replacement inode, extra content | Refusal before effect, all foreign bytes and metadata preserved; bounded secret-safe report. |
| Last-row corruption, stale backup, unsupported schema/descriptor, migration kill | Startup refusal before READY/effects, no file-based automatic repair; backup untouched. |
| Shutdown, hung/lost child, restart contender | Original deadline and worker exclusion; no allocation overlap or custody release before actual exit. |

Include sustained six-producer + late-file/replay tests, status/admin latency and
large-history startup/online clear so the journal does not regress #140/#142 or
admission fairness. Both SLES gate modes and independent review are required.
Preserve failed runs; RC-06 cannot close from a diagram, unit tests alone or one
allocation class. A finite four-class/cut ledger is the implementation acceptance.

## Scope and decisions

**User decision 2026-12-14: option (a), operator-acknowledged retirement, chosen.**
Implementation of this reviewed design is authorized in the six increments below.
The command/audit/recovery design precedes R04-5 implementation. This does not
approve real-state migration, real-host operations, adoption or deletion.
The proposed command, transaction, audit lifetime and crash matrix are in
[R04-5 operator-acknowledged retirement](ALLOCATION-RETIREMENT-DESIGN.md). That
document is design-only for review; it does not implement the command.
User decisions 2026-12-19 additionally accept cancellation-first/offline operation
and audit deletion with eligible history clear. The linked design now separates
R04-5a local proof plus preserved-fence quarantine from R04-5b final-target NFS
proof, whose validity and implementation require lab-NAS qualification. Quarantine
releases quota counting without deletion, adoption, forgetting or resume.
Further user answers on 2026-12-19 extend quarantine to any valid unprovable
normal-effect fence as well as allocations, while preserving all original
custody checks. Cross-job source fences cover only uncertain claim device/inode
identities and exact private claim names. The user's NFS refinement on the same
date additionally holds exact NFS source paths derived from unresolved source
effects, even before quarantine, unless a qualified old-operation release covers
them; quarantine preserves those facts. Local
pathname reuse is immediate under normal checks. This is not a permanent
blocklist. The companion defines the witness, each eligible kind and its cells.

The alternatives and their consequences remain recorded:

| Choice | Consequence |
| --- | --- |
| (a) Operator-acknowledged retirement | A separately approved operator workflow handles the object outside mover deletion. Under guards and actual worker exclusion, the writer verifies the exact fenced allocation/current scope before recording an acknowledgement and retiring the row. The mover deletes nothing and does not infer absence/ownership from acknowledgement alone; remote visibility and unfinished normal custody must still be resolved. Preserve an auditable retirement fact. Requires command/audit/recovery design and tests before implementation. |
| (b) Permanent fencing | No acknowledgement/retirement feature. The unresolved job/scope remains blocked and consumes retained capacity/history indefinitely; cancellation or clear cannot bypass it. Document operational replacement/recovery limits and the resulting availability/capacity cost. |

Neither option authorizes automatic deletion or name-based adoption. Option (b)
is not selected. The mover still deletes/adopts nothing automatically outside the
already specified receipt-proven empty Release path.

The user approved the intent/receipt journal and conservative refusal for
unreceipted existing objects, including the guarded schema-18-to-19 implementation
plan, on 2026-12-14. Migration implementation still receives independent review. No new crates are proposed.
Automatic orphan adoption, orphan deletion/repair UI, broad filesystem scanning,
new timeout contracts, revised NFS guarantees, operational conversion, production
NFS/source-deletion enablement and real-host actions are out of scope. Any need
for these is a separate user question, not an implementation shortcut.

Approved implementation sequence (2026-12-14), separate small PRs from main:

1. **R04-1:** schema/typed journal, fresh state, guarded offline 18→19 upgrade,
   validators and corruption/migration controls. No claim integration.
2. **R04-2:** claim allocation prepare/create/receipt/attach, Retiring before rmdir,
   and claim-class crash cells. [Implementation/control scope](DURABLE-CLAIM-ALLOCATION.md)
   is under review; pending startup reconciliation remains R04-4.
3. **R04-3:** recording/layout, payload and manifest staging classes and their cells.
4. **R04-4:** startup reconciliation/fencing and read-only pending inspection.
5. **R04-5:** short command/audit/recovery design for option (a), then serialized
   operator acknowledgement with an auditable retirement fact.
6. **R04-6:** exact-artifact crash/evidence ledger and operator recovery evidence.

Keep each PR auditable; no RC/FR closure until the entire approved scope has evidence.


## Managed delivery chain amendment (2026-12-15, #159)

The coordinator's measured ~70 ms SQLite COMMIT cost and explicit batching
instruction amend the per-parent receipt-before-dependent-create rule **only**
for the bounded, fully prepared managed destination graph described in
[DURABLE-DELIVERY-ALLOCATION](DURABLE-DELIVERY-ALLOCATION.md#bounded-chain-batching-after-the-commit-profile-2026-12-15).
One durable permission transaction names every slot and known/prior parent before
any create. Per-object create/sync/identity checks remain; intermediate receipt
acks are explicitly non-durable. One final transaction persists the complete
positive receipt set and normal attachment before copy, manifest write or
publication. An interruption anywhere between commits leaves the whole batch
Prepared and fenced, never adoptable/deletable. P1 pending descriptors require
full-group validation; old O1-only binaries refuse them. SQL schema stays 19.
The existing per-object protocol remains the bounded fallback and guarded CLI
path. #160 must incorporate this group refusal on rebase; this amendment does
not authorize replay, automatic orphan cleanup or release of the interim hold.

## R04-4 implementation scope (2026-12-14)

[DURABLE-ALLOCATION-RECOVERY.md](DURABLE-ALLOCATION-RECOVERY.md) records the
new authored startup/per-job-fence and paged-inspection implementation and its
pending validation. The recovery table above remains the safety envelope, not
proof that every permitted operation is implemented/qualified. Following the
coordinator's explicit “never delete/adopt” boundary, this slice does **not**
repeat rmdir for a present Retiring area, even when its empty identity matches;
it preserves/fences it for operator resolution (R04-5). Local durable absence
may retire metadata after fresh exclusion/rechecks/sync; an NFS negative lookup
cannot. Positive receipted objects may resume normal attachment; this is not
name-based adoption. Invalid metadata still refuses startup globally. No user
release gate, target qualification or production enablement is closed here.
