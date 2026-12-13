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

Current schema is 18. Proposed next schema is 19, subject to rechecking the actual
next version when implementation starts. Add these tables in an explicit guarded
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
    phase INTEGER NOT NULL CHECK(phase BETWEEN 0 AND 2),
    receipt TEXT,
    UNIQUE(job_id, kind, file_index, attempt, relative_path),
    CHECK((phase = 0 AND receipt IS NULL) OR (phase IN (1, 2) AND receipt IS NOT NULL))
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

Phase 0 = Prepared, 1 = Receipted, 2 = Attached. A positive create/sync receipt is
committed as Receipted before effects can use the inode. Attachment atomically writes
(or checks identical) the normal `claims`/transfer/manifest fact and marks Attached.
Attached rows remain linked until safe history clear; no automatic journal expiry.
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
4. Read-only paged inspection exposes pending/uncertain allocations. Clear/cancel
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
| Attached, matching normal intent | Existing claim/transfer/manifest recovery and replay, without re-opening completed producer paths. |
| Invalid/cross-linked/unsupported row or conflicting receipt | Corrupt/unsupported-state refusal before READY and effects; no repair-by-deletion. |

A receipt is durable ownership evidence only within the existing protected local
state, provisioned roots, identity and NFS authority assumptions. It does not solve
stale/copied database fencing or reboot inode reuse; R03/R05/R07 remain prerequisites.
If an attachment is rejected after a Receipted empty claim area, only the existing
identity-checked empty `Release` policy may be proposed for safe retirement. Removal
and its durability must settle before retiring its journal row. Never recursively
remove content, remove an unreceipted object or erase uncertain evidence on cancel.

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
| After object/parent sync, before receipt; reply corrupt/lost | Unreceipted existing object preserved/refused, never guessed ownership. |
| Receipt transaction interrupted/applied-withheld | Either Prepared refusal or identical Receipted recovery; no mixed cross-table permission. |
| After receipt, before/during attach commit | Reconcile identical receipt and intent; no effect until attach durability known. |
| After attach, each existing LINK/copy/verify/publication/receipt cut | Existing custody/replay and no-clobber tests still hold; 202 only after full custody validation. |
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

Recommended user decision: approve the intent/receipt journal and conservative
refusal for unreceipted existing objects; approve the guarded schema-18-to-19
implementation plan, subject to migration review. No new crates are proposed.
Automatic orphan adoption, orphan deletion/repair UI, broad filesystem scanning,
new timeout contracts, revised NFS guarantees, operational conversion, production
NFS/source-deletion enablement and real-host actions are out of scope. Any need
for these is a separate user question, not an implementation shortcut.

Suggested small implementation sequence after sign-off: (1) schema/typed journal
and corruption/migration controls, (2) claim allocation integration and crash cells,
(3) recording/payload/manifest allocations with their per-object cells, (4) reviewed
exact-artifact fault/evidence ledger and operator recovery instructions. Keep each
PR auditable; no RC/FR closure until the entire approved scope has evidence.
