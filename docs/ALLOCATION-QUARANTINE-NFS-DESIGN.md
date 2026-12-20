# R04-5 quarantine and final-target NFS proof

**Design only.** This companion to
[operator-acknowledged retirement](ALLOCATION-RETIREMENT-DESIGN.md) records the
**2026-12-19 user decisions**: cancellation-first/offline are accepted; the final
target is an NFS NAS; provide quarantine now and qualify a real NFS absence proof.
The user's further answers on that date narrow the cross-job source fence to
uncertain claim-object identities/private names, accept reuse of source path
names, and extend quarantine to **any valid unprovable custody/effect fence**,
including normal publication/cleanup uncertainty without allocation rows.
**NFS refinement, user decision 2026-12-19:** additionally hold the quarantined
job's exact recorded NFS source pathnames until a qualified settlement witness
closes the old remote operations, then lift only that temporary pathname fence.
Local source filesystems permit pathname reuse immediately under normal checks.
No command, profile, schema or operational change is implemented here. No NAS has
supplied evidence for this proof. Production NFS remains disabled.

## Build order and distinct outcomes

- **R04-5a: local proof plus quarantine**, implementable after this design review.
  Local evidenced retirement removes only the reviewed journal facts. Quarantine
  needs no absence proof and covers allocation or normal-effect uncertainty,
  including NFS, but leaves
  all custody/fence facts present. It also installs the temporary NFS source-path
  fence; only 5b's qualified witness may release it. Local paths have no such
  hold. Neither action deletes/adopts/resumes anything.
- **R04-5b: NFS proof**, implemented only after the lab-NAS method below is
  qualified and reviewed. Qualification uses a disposable probe/fault fixture
  before adding an accepted provider to the service. Until then a service NFS
  negative lookup always refuses retirement; quarantine remains available.
- **R04-6** retains exact-artifact, four-class/cut and final-target evidence.
  Neither completing 5a nor matching mount options closes 5b, R04-6 or an FR gate.
  Release additionally requires **stop failure attributed**, per the user's
  2026-12-19 decision; the existing 1/25 failure remains unexplained.

## Quarantine is a preserved fence with separate quota accounting

Use a separate explicit offline command, proposed syntax:

```text
file-mover --quarantine-job CONFIG --job-id ID --request-id UUID
file-mover --quarantine-job CONFIG --job-id ID --request-id UUID \
  --confirm-review SHA256
```

Default preview, non-root service account, validated original state, actual
old-worker exit and continuous InstanceGuard exclusion are unchanged. Require at
least one typed unprovable fence from the table below. **A valid unresolved normal
effect is eligible, not a reason to refuse quarantine.** This is not a generic
quota bypass for routine completed/cancelled history, a known ordinary failed
attempt or a temporary missing input with no custody uncertainty. Corruption,
missing original state and surviving workers still refuse; quarantine cannot
manufacture valid facts or bypass the lifetime guard. NAS access or a failed
proof attempt is not required first. It never creates a quarantine folder or
moves an object. This is a **metadata quarantine**.

**Cancellation first remains required.** For an uncommitted recording, require
the existing Pending/Cancelled request; do not force Pending to Cancelled while
normal effects remain uncertain. `admin_cancel` skips committed recordings.
For a committed job, the **same `--quarantine-job` preview** must show the exact
typed eligible fence, original fact keys/digests, and that committed-job work
will be stopped. A routine committed job with no eligible uncertainty refuses.
Confirmation binds that fence and work-stop consequence in its review digest.

On confirmed apply, recheck eligibility and insert the committed-job
`quarantine_work_cancellations` row, quarantine audit/member snapshots and
`job_quarantines` marker **in one offline owner transaction**. Insert the work-stop
fact before the marker within that transaction; COMMIT makes work cancellation,
quarantine and quota release visible together. Preserve the recorded Committed
status, ordinary cancel API behavior, receipts and output. **There is no
standalone `--cancel-quarantine-work` command or independently committed stop
request**: rollback/crash before COMMIT leaves no stranded work-stop state,
while COMMIT/reply loss leaves a complete replayable quarantine. No ordinary
cleanup can be disabled through this route without the same typed eligible
fence, preview and guarded confirmation required for quarantine.

The unit is the **whole job**, including every complete pending O1/P1 group and
all normal custody/inventory facts, even if there are **zero allocation rows**. A partial selection may not release a job
slot while leaving unaccounted siblings eligible for effects. Preview streams
that job's allocation units and typed normal-effect facts in bounded pages and
hashes the complete canonical snapshot and fence scope. Do not truncate or split
P1 groups; normal records use their real typed keys, not fake allocation IDs. The owner rechecks
that complete snapshot in the transaction. An oversized reply is paged; no
unbounded JSON/FD list is held and no whole-history scan is needed.

| Quarantine releases at COMMIT | Quarantine always preserves |
| --- | --- |
| One counted retained-history/admission **job slot**. | The jobs/files row set, UUID/replay facts, original allocation IDs/descriptors/phases/receipts and worker epoch, and every normal claim/transfer/manifest/reservation fact. No job is forgotten. |
| That job's contributions to **source and destination admission-byte limits**, both normal retained facts and pending allocation charges. | The corresponding custody/inventory evidence and a separately reported estimate of quarantined bytes. Neither a physical disk-space measurement nor a claim that files were freed. |
| Quota capacity for new jobs, including immediate local source-path reuse or NFS reuse after qualified settlement, with a different object. | The old job's effect fence and the narrow cross-job claim-object keys: no timer retry, allocation replay, create, copy, publication, cleanup, deletion, adoption, resume or automatic quarantine expiry. |

Use a durable `job_quarantines` marker, linked to an action-specific
resolution audit, while **keeping the live allocation rows**. `Fenced` and
`Resolved` quarantines both remain off quota until eligible history clear; there
is no command to restore a quarantined job to Running or counting. This prevents
quota from suddenly returning when its pending journal is later retired. The
**same narrow claim-object fence and old-job effect prohibition persist in
Resolved until successful eligible history clear**; Resolved is not an effect
permit or a source-path fence.
Established 202 replay stays an established replay; pre-handoff cancelled retries
still refuse. Neither can start new effects. Never delete reservations as a
shortcut: retry discovery's reservation/claim invariant remains intact.

Current admission uses `count(*) FROM jobs`; current retention derives bytes from
claims/transfers plus pending claim kind 0 phases 0/1/3 and payload kind 2 phases
0/1. Introduce one shared **counted-job predicate**: a job counts only if it has
no quarantine marker. Apply it consistently to admission, limit reload/recheck,
claim/transfer capacity checks and quota reports. Skip all contributions of a
quarantined job; don't merely skip its pending allocations and leave its known
retained copies blocking admission forever. Raw tracked-job/inventory counts
remain separately available and accurately labelled. State-empty/enrollment and
corruption checks still consider **all tracked jobs**, including quarantine;
never reuse the quota predicate to authorize re-enrollment over retained custody.

All live quota counts and byte totals are **derived from authoritative rows**, never
stored as mutable counters or restored from audit snapshots. Apply the quarantine
predicate inside **each retention query**, including the pending kind-0 allocation
scan and the kind-2 allocation-to-claims join in `retention.rs`, as well as normal
claim/transfer contributions. Filtering only `count(*) FROM jobs` is insufficient:
quarantined pending rows must not keep consuming byte admission capacity.
Both pending queries correlate the exclusion to the allocation row's job ID
(`NOT EXISTS (SELECT 1 FROM job_quarantines q WHERE q.job_id=a.job_id)`,
with `a` the allocation alias); excluding only the outer job count does not do so.
Before/after values recorded in an audit are immutable evidence of that commit,
not a current count, balance, decrement instruction or source of effect authority.
Apply the same job predicate to normal claim/transfer charges for quarantines
with no allocation rows; a pending-row-only filter would not cover them.

Reports expose `counted_jobs`, `quarantined_jobs`, counted source/destination
bytes and quarantined known/reserved-byte estimates. Keep existing raw inventory
fields truthful; add explicit quota breakdown fields rather than silently
renaming raw retained counts to counted values. Any admin-wire exposure needs
its contract/tests updated in the implementation PR; no new remote action is
part of quarantine. Unknown allocation or normal effects
stay explicitly **unmeasured/uncertain**, not zero physical usage. A matching
normal fact and pending charge retain the existing formula until the counting
predicate excludes the job; do not invent a second deduplication policy. Actual
free-space sampling, local-state disk-full protection, custody guards and valid
non-quarantined charges remain real checks. Quarantine releases retention quotas;
it cannot promise admission onto a full or unavailable filesystem or bypass an
unrelated safety refusal. Quarantine metadata can grow on local disk and requires
operator resolution; it is never evicted to reclaim quota.

### Eligible fence kinds and their retained evidence

Every eligible kind releases **one counted job/history slot and that job's full
derived source/destination admission-byte charges** at the same job-wide COMMIT.
Release only its actual contributions: a normal-effect-only job does not invent
pending-allocation bytes, and an already deleted/removed fact does not release
bytes twice. This common release is **Q** in the table. All original facts remain
available in raw inventory and the audit; no physical space is claimed as freed.

| Typed fence kind | Eligibility/evidence retained | Releases | Still fenced/preserved |
| --- | --- | --- | --- |
| Allocation outcome unknown | Valid unresolved O1 Prepared/Receipted/Retiring or complete P1 group, including dependent sets. | Q | Original journal and planned private names; known claim-object identities. No allocation continuation/receipt/attach. |
| Claim outcome unknown | Normal `claims` intent with `done=0`, or a persisted claim custody conflict that prevents proving the original move/link/unlink outcome. No allocation row is required. | Q | Exact ClaimIntent/receipts, private claim names and known uncertain claim device/inode identities. No link, unlink, handoff confirmation or source release is inferred. |
| Copy/verification outcome unknown | Transfer Intent/Copied/Verified whose completion, bytes or hash cannot be proved under existing checks. An ordinary retryable error alone is insufficient. | Q | Exact attempt, staging inode/receipts, sizes/hashes and normal source custody. No copy, verification-success promotion, retry or new attempt. |
| Payload publication outcome unknown | PublishIntent or conflicting publication evidence/identity at another phase, including NFS reply loss. | Q | Stage/target identities, original publish intent and both-name evidence; existing no-clobber/ownership rules. No publication, removal, adoption or fabricated Published result. |
| Manifest/commit outcome unknown | Manifest intent/allocation/write/publication or contradictory phase-4 evidence, whose actual outcome cannot be proved. | Q | Exact manifest bytes/hash, inode/receipt and phase. No rewrite, publication or new Committed response; already recorded Committed stays recorded. |
| Manual deletion outcome unknown | Retained-source or destination deletion target/pass whose unlink/result is uncertain, rather than simply queued. | Q | Exact authorized target/pass, ownership and intent/results. No further unlink, auto-retry or invented Deleted result; committed output remains protected. |
| Automatic source-cleanup outcome unknown | Source-cleanup Intent/failed-persistence uncertainty after commit, including uncertain removal/remote completion. | Q | Authorization, source claim identity, committed manifest and cleanup facts. No retry/unlink or invented Removed result. Existing Committed status is preserved; work cancellation is required. |
| Custody/identity observation unprovable | Valid original metadata, but a missing/changed/inaccessible scope, inode or receipt prevents proving one of the above effects. Capture that underlying kind plus this reason. | Q | Original pins, identities and evidence; no rebinding, repair, re-enrollment or adoption. Global state/guard validation remains mandatory. |

Do not require these effects to be settled before quarantine: preserving their
uncertainty is its purpose. Require actual workers to be gone, freeze the whole
job and leave every normal-effect custody check intact. Metadata corruption,
invalid original descriptors, an unavailable local state/guard or merely wanting
to evade a full history limit are **not** new eligible fence kinds. If a future
protocol adds an unprovable fence, extend this typed registry and its cells;
never silently treat an unknown effect tag as safely handled.

### Accepted claim-object fence and temporary NFS pathname hold

**User decisions 2026-12-19:** the persistent cross-job claim fence covers only
recorded uncertain device/inode identities and exact private claim names of
unresolved claim rows/claim-allocation descriptors, under original scope
authority. Missing receipt identity is not authority to invent an inode from a
current same-name object. These object/private-name fences persist through
Resolved until proof-backed eligible history clear.

For **local source filesystems**, a new UUID/job reusing the same source pathname
with a different object is accepted immediately under normal admission/custody
checks. The same uncertain device/inode at another name still refuses; rename
or hard-linking does not evade that fence. No source-directory/root/prefix fence
or quarantine-specific destination-wide admission fence is added. Existing
ownership, link-count, alias and no-clobber checks remain.

For **NFS source filesystems only**, also fence **each exact recorded source
pathname** of the quarantined job while its old remote operations lack a
qualified settlement witness. The set is the original canonical source-root/
relative-directory/file paths under the stored binding/export authority, not
siblings, prefixes or a newly scanned directory. It blocks even a different
inode at that exact path until settlement; unrelated names remain eligible.
Record it with the quarantine transaction. Classify the source from its original
validated filesystem/binding metadata, never a caller assertion or current leaf
lookup. A local source with an NFS destination gets no NFS source-path hold.

**This is not a permanent blocklist.** The qualified witness defined with 5b
below permits an explicit atomic release of the pathname set **before object
resolution or history clear**, even while the job remains Fenced. Afterwards a
new object at the same pathname is accepted under ordinary checks; the old
claim-object/private-name fence and old-job effect prohibition remain. Release
neither proves absence nor resumes/reconciles the old job. Timeout, elapsed time,
process exit, an operator assertion or quota release cannot lift it. No witness
is qualified today, so 5a installs/retains the NFS hold and 5b supplies its
release method only after lab-NAS qualification.

**Accepted fail-closed availability cost:** device/inode identifiers can be
reused. An unrelated object that reuses a fenced device/inode can therefore be
refused until eligible history clear removes that fence. Do not auto-expire the
fence, infer a new owner from a pathname/timestamp, or weaken its identity match
to avoid this false positive. This identity-reuse cost is separate from the
NFS-only pathname hold, whose lifetime ends with the qualified settlement proof.

### Scope fence and crash-safe transaction

Keep a validated indexed `quarantine_claim_fences` projection of the original
uncertain claim facts: known device/inode and exact private-name keys with source/
namespace authority and audit provenance. Rebuild/check it against the immutable
snapshot; never derive it from whatever now occupies an old pathname. A
publication-only quarantine creates no extra source fence for settled claims.
The projection survives allocation retirement and Resolved until history clear.
Keep the separate immutable `quarantine_source_paths` set for NFS source names,
with a nullable `released_by_operation` reference. A qualified `settle_paths`
audit and release references commit atomically for the complete original path
set. Validate its digest, original operation scope/epoch and witness coverage;
no independently toggled boolean or mutable quota counter is authoritative.
Admission and claim preparation check exact unreleased path keys independently
of inode fences, including after restart; stale cached eligibility must recheck.

All actor predicates must check quarantine **before** continuation: startup
R04-4, normal-effect startup recovery, claim/timer discovery, allocation prepare/receipt/attach, delivery, admin
retry, cleanup/deletion and direct CLI effects. In particular, startup may not
recreate a quarantined Prepared+absent object. Skip the entire R04-4 continuation
for quarantined jobs, **including metadata-only Retiring+absent retirement**:
the journal is unchanged until an explicit reviewed resolution command. This
also applies after restart. Metadata-only cancellation settlement/inspection
remain permitted when their normal safety checks pass; unresolved normal effects
still prevent settlement until a valid kind-specific disposition exists. A
committed-job work-cancellation record is visible only with its quarantine
marker. Every actor must test `job_quarantines` independently of
`cancellations::requested`: the latter remains false for committed jobs and
cannot protect them. Apply this check to both Fenced and Resolved, before any
target-selection preview, command preparation or dispatch and again in the owner
mutation. Stale queued/cached eligibility cannot override the marker. The
work-stop record is not a normal effect-outcome receipt.

In one immediate owner transaction: recheck the existing uncommitted-job
cancellation or the committed-job preview's explicit work-stop confirmation,
typed fence eligibility, actual worker exclusion and complete job snapshot,
including every uncertain normal effect. For committed jobs insert the linked
work-stop record as part of this same transaction. Do not require normal-effect
settlement. Insert the immutable quarantine audit and member snapshots; insert
the quarantine marker and, for an NFS source, the unreleased exact-path set;
record before/after counted
jobs/source/destination bytes. **Do not remove or rewrite allocation rows.**
The marker's visibility, effect exclusion and quota release are atomic. No
actor may cache permission across that commit. Actual process/worker exclusion
prevents an already-dispatched effect from racing the offline command.

Use the primary design's proposed schema-20 `custody_resolution_*` tables and
`job_quarantines` (generalizing the earlier allocation-only table proposals), with action in
the request digest and typed outcome `quarantined_preserved_unproven`. Quarantine
has no absence proof. Audit members have a typed `fact_kind`/`fact_key`: allocation
IDs for O1/P1; job/file/attempt keys for claims/transfers; job for manifests;
job/pass/kind/file/attempt for deletion; job/file for source cleanup. Store exact
canonical original rows and relevant receipts/pins, uncertainty reason and
snapshot digest. Non-allocation facts have no fabricated allocation ID or phase.
An allocation can appear in quarantine and later retirement audits; only a
proved retirement deletes that allocation row. Normal facts are preserved, not
deleted by quarantine. Validate all typed snapshots, complete P1 membership,
audit/marker links and sequence high-water marks. Add a job-keyed
index for quota/fence predicates; an empty quarantine set must not reintroduce
#140/#142 history or per-file scans. Migration preserves all prior facts and
starts with an empty quarantine set; old binaries refuse schema 20.

A different request UUID targeting an already quarantined job returns
`already_quarantined` without a second release or duplicate quarantine snapshot.
Exact replay retains its original outcome; a later resolution is a different
action with its own review and audit, not a second quarantine. Audit replay
validates its own stored snapshot in bounded pages without loading current live
allocation units or running filesystem observations.

Lost-COMMIT-ack replay uses the **first UUID audit lookup** and stored request/
review digests before live-unit eligibility or any child. Exact replay performs
no further release; conflicts refuse. If eligible history clear later removes
the audit, return **no longer tracked; outcome unknown**, not assumed success.

### Evidence required for `externally_handled`

`externally_handled` is a **proved disposition**, never an operator assertion or
an escape from normal custody checks. For each selected fact, build a complete
bounded set of uncertain names/known aliases and object identities from its
original intent, assignment and receipts. Require at least the **same reliable
managed-scope absence proof as allocation retirement for every member**, bound
to the request/review, fact keys, full name/identity-set digest, original scope
pins and current maintenance lifetime. Known receipted claim inodes require the
same complete bounded renamed-inode/private-namespace check. A missing member,
unsearchable identity/alias scope or partial enumeration leaves it Fenced.
This proves the required managed-scope disposition, not global inode destruction.

On NFS additionally require the R04-5b **qualified prior-operation settlement
witness**, uncached server absence/identity observations and target durability
proof. Neither a human statement, pathname ENOENT, a stale handle, timeout nor an
unqualified cache hit is evidence. If a corresponding identity/name cannot be
proved absent by the qualified method, retain quarantine; don't infer that it
was handled somewhere else. Same-filesystem relocation remains possible only
when all these managed-scope checks pass; no external object is adopted/deleted.

| Fact kind | Minimum evidence for `externally_handled` |
| --- | --- |
| Allocation O1/P1 | Reliable absence for every selected allocation name, all possible child/dependent names and known receipted identity aliases; complete P1 coverage and retirement's root/parent/namespace checks. |
| Claim | Reliable absence for all uncertain private claim-area/file names and known claim identity aliases; complete receipt-inode namespace check and original ClaimIntent custody checks. Unknown original link/unlink outcome is not resolved by the producer path string or a different current object. |
| Copy/verification | Reliable absence for every uncertain attempt staging/partial name and known stage-identity alias; retain positive original source-custody evidence. No claim that partial bytes verified or a copy completed. |
| Payload publication | Reliable absence for both stage and possible published names and all known aliases of the original stage identity, with the original publish intent/no-clobber checks. A present target needs a separately proved `settled_applied_preserved` outcome; it cannot be labelled externally handled. |
| Manifest/commit | Reliable absence for every uncertain staging/publication name and manifest-identity alias; bind exact bytes/hash and original phase/commit evidence. Preserve any already recorded Committed status; absence is not a replacement commitment receipt. |
| Manual deletion | Reliable absence for each uncertain authorized target and identity alias under its original pass/ownership proof. Record external disposition, not a successful mover unlink or an incremented Deleted count. |
| Source cleanup | Reliable absence for every uncertain held-source/file/area name the recorded cleanup could affect, plus known claim-identity aliases and original cleanup authorization/manifest evidence. Never fabricate Removed. |
| Custody/identity observation | Restore/prove the original scope authority and satisfy the underlying kind's complete name/identity checks. A replaced/unavailable scope, unknown location or failed identity proof leaves quarantine intact; no rebind/adoption waiver. |

Each proof is persisted in the resolution audit and checked for full coverage
before Resolved or eligible clear. **Never remove a claim-object fence without
its required proof**: Resolved itself retains the fence, and clear must refuse
if any original claim identity/private name lacks a valid disposition/proof.
A bare marker, expired deadline or operator note cannot substitute. If no such
proof method is supported for a kind, `externally_handled` is unavailable for
that kind; the quarantine remains Fenced and off quota.

### Later operator resolution and audit lifetime

The operator restores storage and handles preserved objects outside mover
operations. A matching filesystem inode is never adopted merely because it was
likely created by the old worker. Allocation retirement still refuses present
unreceipted objects. Normal-effect resolution can observe a previously authorized
positive outcome only under that effect's full original custody/receipt checks;
it never adopts a new object by matching a name. Unproven outcomes retain their
narrow object/private-name fence.

After external handling, the normal reviewed retirement command can retire a
complete selected allocation dependency set using local proof in 5a or
**qualified** NFS proof in 5b. For normal effects, propose the explicit offline
`--resolve-quarantine CONFIG --job-id ID --request-id UUID --confirm-review SHA256`
(default preview without confirmation). It records a kind-specific disposition
only after original intent/identity/hash/receipt and qualified visibility/
settlement checks establish `settled_applied_preserved`, `settled_not_applied` or
`externally_handled`. These audit dispositions are not success receipts and do
not rewrite old phases as Claimed/Published/Committed/Deleted/Removed. No step
may complete a copy, unlink, publication or adoption to make its proof succeed.
A positive observation requires the existing original custody proof; an
unreceipted object cannot be adopted. If proof needs another mover effect, keep
the quarantine instead. `externally_handled` must satisfy the preceding evidence
table in addition to those checks. Unsupported normal-effect resolution stays a
named unqualified kind; broad quarantine coverage does not fabricate proof. Each resolution audit links the originating quarantine. In the
same owner transaction as the last valid resolution, mark quarantine `Resolved`
only if every captured uncertainty has a valid kind-specific disposition, no
allocation uncertainty remains, and original normal custody checks pass. A bare
"operator handled it" is insufficient. Its job's work stays cancelled and off
quota; existing recording status/receipts, including Committed, are preserved. Normal safe cancellation settlement is still
required before history clear; no resume or return to quota is implied. Extend
clear/terminal-settlement predicates only for complete, evidenced quarantine
dispositions under their original custody checks; never merely because a marker
exists. Pending normal facts without such proof still block clear. The recording
cancel API continues to skip committed recordings. The
narrow claim-object fence and old-job effect prohibition continue after Resolved
and after restart, until history clear removes them with the job and audits.

Unresolved quarantine **blocks history clear**, but holds no counted history
slot. This is distinct from group-50 forgetting. On successful eligible clear,
delete the quarantine marker, claim-fence projection, work-cancellation record,
settled source-path set and all linked resolution audits/member snapshots with
the job, as the user accepted on 2026-12-19. Preserve only identity-free
sequence high-water marks. Never keep a hidden UUID/path tombstone after clear.
A held NFS path set cannot be bypassed by clearing history: clear requires valid
release references for every original path, backed by the qualified settlement
audit, as well as complete kind-specific resolution, or refuses unchanged.
Clear performs no implicit settlement or release.

| Crash/refusal cell | Required result |
| --- | --- |
| Preview, corrupt state, changed selection/cancellation or old worker still alive | No marker, quota change, effect permission or object change. Valid normal-effect uncertainty is eligible; NAS absence is not required for quarantine. |
| Committed cleanup/deletion fence; recording cancel API skips | Require the same typed eligible fence and confirmed preview. One transaction commits work-stop + marker/audit + quota release; recording/manifest remain Committed. A routine committed job or mismatching/stale fence preview refuses with no work-stop record. |
| Death after committed work-stop insert, audit/member insert or marker insert, before COMMIT | All roll back, including work-stop; no stranded job. Original quota/fence remain. After COMMIT/reply loss, every linked fact exists and exact replay returns the recorded quarantine. |
| COMMIT succeeds, reply lost, coordinator dies | Reopen sees marker plus audit, journal unchanged and job off quota; all effects remain fenced. Exact replay releases nothing twice. |
| Startup R04-4 with quarantined Prepared+absent or Retiring+absent, also mixed O1/P1 dependencies | Skip the whole startup continuation, including the otherwise metadata-only Retiring+absent retirement. Journal, marker and audits remain unchanged: no recreation, receipt, retirement or adoption. Jobs using other objects, including immediate local pathname reuse and NFS reuse after qualified settlement release, still admit/progress at the quota boundary. |
| History clear while quarantine is Fenced | Refuse and change nothing: job/UUID, journal, custody facts, marker, audit, sequences and derived quota totals are unchanged. |
| Same-UUID established 202 replay, admin resume, missing-reset, admin retry and retry-scope discovery; Fenced/Resolved, each before/after restart | Established 202 returns only the existing historical replay, with no new effect. Every other action refuses or is a no-op; discovery excludes the job. No deadline/review-state mutation, retry scheduling, worker dispatch, new receipt or filesystem effect. |
| Committed quarantined job, Fenced/Resolved × before/after restart: manual delete preview and start | Both refuse before actionable target selection, confirmation/pass creation or unlink dispatch; no target/pass/result/authorization mutation. Test with no recording-cancellation row to prove quarantine, not `cancellations::requested`, protects it. |
| Same committed-job matrix: source-cleanup retry | Refuse/no-op before retry-state mutation or scheduling; keep original cleanup authorization, attempts/results, claim/manifest bytes and quota evidence unchanged. |
| Same committed-job matrix: automatic cleanup dispatch | Exclude job during discovery and recheck before command preparation/dispatch. No queued worker or unlink, including a stale pre-quarantine candidate and restart with cleanup enabled. |
| Same committed-job matrix: retention-driven deletion | Quota pressure never selects/prepares/dispatches deletion for this job; direct Store/CLI entry points also refuse. No audit-marker state authorizes eviction of preserved bytes. |
| Re-enrollment or binding change when all remaining jobs are quarantined | Refuse as non-empty tracked state; preserve original enrollment/bindings, job/journal/audit facts and all objects. Zero counted quota is not empty state. |
| Same-FS external relocation; uncertain server outcome; NAS offline | Quarantine can preserve uncertainty and release quota without claiming physical space or absence; a live old worker still prevents the command. |
| Local source path reuse with a different inode; same uncertain inode at a different name; private-claim-name reuse | Accept the new object immediately under ordinary checks; still fence the uncertain device/inode and private claim name. Test before/after restart and Resolved, preserving old/private and new bytes. No local pathname/prefix hold. |
| NFS source path reuse before settlement, including a different inode; source local but destination NFS | Exact held NFS source names refuse before admission/claim effects; unrelated source names progress. Local source paths remain reusable immediately even with an NFS destination. |
| Admission/claim eligibility selected before quarantine installs the NFS path set | Owner/dispatch recheck sees the held exact path and refuses the source effect; a cached permit cannot race the new fence. Existing historical 202 replay is still a no-effect replay, not new admission. |
| NFS source path reuse after qualified release, with job still Fenced or Resolved | Accept a different object under normal checks without waiting for object retirement/history clear. Keep old job stopped and old inode/private-name fences intact. The witness does not claim absence or successful old publication. |
| Unqualified, missing/stale/wrong-epoch or partial witness; elapsed timeout or old process exit only | No path release, marker/receipt/phase or quota change. Return a named proof refusal; do not turn settlement uncertainty into absence. |
| Witness observed but death before owner COMMIT; rollback during release-audit/path-reference writes | All original exact paths remain held after reopen; a fresh apply needs valid guarded witness coverage. No partially released set. |
| Path release COMMIT succeeds, reply lost, process restarts | Audit and complete release references survive together; audit-first exact replay performs no second release. Reused paths are available under normal checks, while claim-object and old-job effect fences remain. |
| `externally_handled` missing any name/identity proof, renamed receipt scan incomplete or NFS witness unqualified | Refuse resolution/clear; keep every claim-object fence, marker, original fact and quota exclusion unchanged, even if an operator says work is complete. |
| Inode reuse while Fenced/Resolved, before/after restart and before clear | Matching device/inode remains refused as an accepted availability cost. Only proof-backed eligible history clear removes the fence; no auto-expiry or pathname heuristic. |
| Partial proved resolution, resolution COMMIT/reply loss | Retire only proved complete units, retain other journal facts, keep job off quota and fenced. Replay doesn't release twice. |
| Last valid resolution / history clear rollback / clear COMMIT | Mark Resolved only with complete kind-specific proof; work remains cancelled and off quota, original recording status is preserved, and the narrow object fence persists through restart until eligible clear. Rollback restores marker/audits/work-stop/fence projection/facts; committed clear forgets all linkage and removes the fence. |

Tests pin all counted and quarantined totals before/after, including normal
retained bytes, pending source/destination bytes, directories/manifest zero-byte
charges, unresolved physical bytes and same-FS relocation. At the exact job/byte
limit, one explicit quarantine must permit a disjoint new job while retaining
all old bytes/facts, refusing any new effect for the quarantined UUID/uncertain
claim inode/private name, and accepting local pathname reuse immediately.
For NFS, assert exact-name refusal before the witness and acceptance after
qualified release, independently of object resolution and quota counts. Test reload,
rollback, reply loss, reopen, parallel callers and audit clear. No timing or
capacity bound is relaxed and no automatic deletion follows.

### Per-kind crash/refusal acceptance

Run the generic transaction/replay/restart/clear cells above **for every fence
kind**, including zero-allocation normal-effect jobs. Pin Q's exact before/after
job/byte totals, preserve every original fact/receipt and verify no destructive
syscall. Add these effect-specific cells:

| Kind | Crash/unknown input and required refusal/preservation |
| --- | --- |
| Allocation | Every O1 boundary and P1 mid-chain crash; keep all members/objects. Quarantine needs no receipt; startup performs neither creation nor Retiring+absent retirement. |
| Claim | LINK/source-unlink pending, applied/reply withheld and worker death; quarantine preserves exact normal ClaimIntent and never confirms handoff. On NFS hold the exact old source path before settlement; after a qualified release accept a new inode there and test delayed/replayed old mutations: any late damage invalidates the witness and fails the target cell. Local pathname reuse is immediate under ordinary checks. Same uncertain inode/private-name reuse refuses. |
| Copy/verification | Copy/verify interruption, partial bytes or hash uncertainty; staging/source bytes and original phase/hash remain. No copy, hash-success promotion or delivery retry on restart. |
| Payload publication | LINK/rename publication pending or applied with reply withheld; preserve both names and identities. No clobber, unlink or inferred Published state. Resolution without full original custody/settlement proof refuses. |
| Manifest/commit | Write/sync/publication reply loss before local phase update, or contradictory phase-4 evidence; freeze exact bytes/hash/phase, emit no new commit success and never uncommit an established recording. Missing or mismatched proof refuses resolution/clear. |
| Manual deletion | Source or destination unlink applied/unknown before result persistence; preserve target/pass/results without another unlink or fabricated Deleted count. Known unaffected retained objects stay protected. |
| Source cleanup | Post-commit removal pending/applied-withheld before persistence; preserve cleanup authorization/claim/manifest, no auto retry or Removed invention. A crash before atomic work-stop/quarantine COMMIT rolls back both; after COMMIT both persist, with Committed status unchanged. The committed-job refusal matrix must pass in Fenced and Resolved, before/after restart. |
| Custody observation | Valid intent but unavailable/replaced inode/root/marker/receipt; quarantine only the original valid facts and object fence, without rebinding or adopting replacement data. Invalid/corrupt metadata or a live guard still refuses. |

For each kind test (a) audit/marker transaction rollback, (b) COMMIT/reply loss
and exact replay, (c) full restart with zero redispatch, (d) failed resolution
and fenced clear (no change), (e) only complete proof marking Resolved, and
(f) unchanged narrow fence until eligible history clear. Repeat normal effects
on the qualified NAS with actual delayed/replayed operations; pre-call pauses
alone do not prove safety. R04-6 retains every unsupported/unobserved cell.

## R04-5b candidate NFS absence profile: NMP-41R

**UNQUALIFIED; no proof valid until lab-NAS evidence exists.** NMP-41R is a
proposed verification-capable target profile, not a claim about the user's actual
NAS or a silent amendment to the buffered
[NMP-41B](NFS-MOUNT-PROFILE.md). Inventory may require a different explicit version
profile; it must receive its own evidence rather than negotiate a fallback.

| Property | Required candidate and refusal |
| --- | --- |
| Protocol/transport | Effective NFS **4.1**, TCP, one qualified server/export path; record NAS model/firmware, server scope, client kernel/nfs-utils, negotiated options and share layout. v3/4.0/4.2, referrals, pNFS or multipath require separate qualified profiles. |
| Retry | `hard`; reject soft/softerr/softreval. A controller timeout is not a negative result or remote-operation cancellation. |
| Name cache | Effective `lookupcache=none` on the exact managed mount, not merely a command-line request or a second mount's declaration. |
| Attribute cache | Effective `actimeo=0`, i.e. all acregmin/acregmax/acdirmin/acdirmax are zero. Keep ordinary buffered writes explicit; `noac` is not a substitute for the complete profile. |
| Sharing/identity | Original mounted filesystem, binding, marker, root/parent/namespace FDs and pins. Inventory every same-export/shared-cache alias. Reject a cached first mount whose options override a later verification mount. No nosharecache workaround, fresh namespace or alternate mount to evade old-operation exclusion. |
| Authorization/durability | Same qualified service UID/GID, private paths and network/export security model; actual export and namespace durability must be evidenced. Pin options/security; do not weaken the existing binding to make a probe pass. |

These cache distinctions and first-mount sharing behavior come from Linux
[nfs(5)](https://man7.org/linux/man-pages/man5/nfs.5.html). The service never mounts,
remounts, changes sysctls or flushes host caches. Required configuration is an
operator-provisioned **future qualified profile**, not authority to alter a
current host. Existing NMP-41B pins do not become NMP-41R pins automatically:
any transition needs reviewed original-state/binding compatibility evidence.
Until then those old uncertain jobs can remain quarantined; don't re-enroll them
blindly or discard the previous scope proof.

### Settlement witness and release of exact NFS source paths

The witness is a **qualified closure of the old mutation set**, not an absence
lookup. It must establish that every old remote request/retry/replay/writeback
capable of changing the recorded source names is complete or definitively
unable to apply later. Cover authorized link/unlink/rename/create/removal work
and all relevant client/server/session epochs, including delayed accepted
operations whose reply was lost. A target method may conservatively cover the
whole old client/export if per-job attribution is unavailable, but releases only
this job's exact recorded path set. It must prevent a late old operation harming
a newly admitted inode at the reused path, including the supported NAS recovery/
failover/replay cases. There is no generic sleep, lease expiry or assumed NAS
barrier API that provides this proof.

Require actual old-worker exit and original custody **plus** the lab-qualified
kernel/session/server observation method. Persist the witness's version,
evidence/profile ID, client artifact/kernel/NAS tuple, original binding/export,
client/server/boot/session identifiers, old-worker/request-set digest, complete
source-path-set digest and qualified closure evidence. A new/mismatched scope,
uncovered request, partial path set, stale epoch, unresolved writeback or replay
possibility refuses release. These are proof facts and their provenance, not an
operator-provided assertion. Bind the observation to the reviewed request and
current maintenance exclusion; qualify the method's behavior across the target's
permitted restart/failover cases before calling it durable settlement.

Settlement and absence are distinct provider capabilities. A settlement-only
witness may qualify against the **original buffered mount/profile**, including
NMP-41B if the lab proves that method there. It does not require a remount or
rewritten binding to NMP-41R and may not use cache settings as a drain guarantee.
The separate absence proof still requires its qualified uncached lookup profile.
Qualify and record each capability/profile explicitly, avoiding a circular
requirement to change an unsettled job's mount just to establish settlement.

Proposed offline command, preview by default:

```text
file-mover --settle-quarantine-paths CONFIG --job-id ID --request-id UUID
file-mover --settle-quarantine-paths CONFIG --job-id ID --request-id UUID \
  --confirm-review SHA256
```

After the standard first audit lookup, a new operation observes the qualified
witness; the owner rechecks the original job/path/request-set digests under held
guards. In one transaction insert the typed `old_remote_operations_settled`
audit (`settle_paths` action) and set release references for **every** original
NFS source-path row. No partial/subset release, normal receipt/phase mutation,
object adoption or deletion is allowed. Counts remain derived and unchanged.
Return historical proof on exact replay, or no-longer-tracked/outcome-unknown if
eligible clear removed it; never reconstruct a path tombstone. Local-source
jobs have no held set and need no such command or witness for pathname reuse.

Settlement release does **not** retire allocations, prove an object's absence,
mark a normal effect successful, change cancellation, or unfreeze the old job.
Conversely an absent-name observation or quota release cannot substitute for
settlement. The same qualified settlement witness can supply the prior-operation
closure prerequisite of NFS absence/disposition proof below; the latter still
needs its independent name/identity and durability checks.

### Cache-bypassing method and its limits

1. Prove actual old-worker exit and acquire original custody. Establish the
   **target-qualified settlement witness** for prior requests/writeback before
   the verification window. Neither process exit, a free flock, a fixed sleep,
   a successful new LOOKUP nor session EOS by itself proves that every earlier
   remote mutation is finished. The lab must identify and validate a usable
   kernel/session/server observation for the target. Do not assume a NAS barrier
   API exists. Use the witness requirements above; if settlement cannot be
   established, keep quarantine and its exact NFS source-path hold; no proof.
2. Under the exact uncached profile, walk descriptor components through pinned,
   no-follow FDs. Issue kernel `fstatat`/lookup of the selected name (or first
   missing selected ancestor). The qualified path must cause a **fresh NFS
   LOOKUP returning server NFS4ERR_NOENT for that exact parent filehandle/name**.
   Re-read root/parent identity, ownership/mode and mount pins with uncached
   attributes; recheck after the lookup. Never turn EACCES, ESTALE, I/O error,
   timeout, an unqualified cache hit or missing authority into absence.
3. For renamed receipted claims, require a complete bounded fresh namespace
   enumeration plus per-entry identity checks. Cached getdents output is not a
   complete search proof: lab traffic/server trace must show the required fresh
   READDIR sequence/cookie verifier. If the kernel path cannot ensure this, that
   class remains unqualified even if simple payload-name LOOKUP qualifies.
4. Require target namespace durability/settlement evidence for the operator's
   completed handling, then repeat the fresh lookup/pin checks. A directory
   fsync returning locally with no attributable RPC is not a NAS barrier or
   power-loss proof. A change of server epoch, failover, mount, parent or scope
   invalidates this window; restart the proof or retain quarantine.
5. Bind the result to request/review/unit digests, current maintenance epoch,
   qualified profile/evidence ID, mount/kernel/NAS tuple, scope identity and
   witness/window. The writer rechecks rows and proof while guards remain held,
   then commits the audit/retirement. An exact replay reports that historical
   result only, never fresh absence. All nonqualified tuples refuse retirement.

This bypass method uses uncached kernel name lookups, not a new NFS RPC stack.
`statx(AT_STATX_FORCE_SYNC)` refreshes attributes; it alone is not this namespace
or settlement proof and can induce writeback. It is not required, avoiding an
unqualified newer syscall/libc requirement in the SLES artifact.
[statx(2)](https://man7.org/linux/man-pages/man2/statx.2.html) documents that limit.
NFSv4.1 session sequencing is useful evidence to correlate requests, not an
application-wide drain guarantee: [RFC 8881 §2.10.6](https://www.rfc-editor.org/rfc/rfc8881.html#section-2.10.6).

Normal-effect resolution is not reducible to an absent name. A positive
publication/manifest outcome requires the original intent, owned inode/receipt,
bytes/hash and no-clobber checks; source claims and deletions require their
original identity/outcome proofs, not a new object's current pathname. Absence
plus quota release cannot prove a copy, publication or unlink succeeded. The
same target-qualified settlement window must prevent a late old effect from
invalidating the proof or harming a new inode at a reused source path. An
unprovable positive outcome stays quarantined, with no adoption or redispatch.

### Lab-NAS evidence gate and failure matrix

The **lab NAS**, not the shared WSL/container fixture alone, must produce a
reviewed report bound to exact client artifact/build modes, kernel, NAS firmware,
exports, security/account, original mounts/options, bindings and same/separate
source/destination layouts. Keep packets or server-side equivalents with monotonic
syscall intervals and filehandle/name attribution. Encrypted traffic requires a
qualified server/kernel trace or other equivalent attribution; an opaque capture
is not a pass. Freeze hashes and reports in the R04-6 ledger; don't rely on expiring
CI artifacts. Runtime provider acceptance is limited to that evidenced tuple.

| Required evidence/fault | Pass condition or retained refusal |
| --- | --- |
| Seed a negative cache, create externally; seed positive cache, remove externally; change directory attributes | Fresh verification observes the server's present/absent outcome, and LOOKUP/GETATTR attribution proves cache bypass. Repeat after client/server reconnect. Buffered NMP-41B and wrong cache options are negative controls for absence; a settlement-only capability needs its own separately qualified profile evidence. |
| Alternate aliases/shared first mounts, remount/profile mismatch, scope/marker/UID change, symlink and selected absent ancestor | Refuse or obtain the exact qualified scope proof; never credit a local path miss, copied marker or alternate client's cache. |
| Late LINK/UNLINK/RENAME/MKDIR/CREATE, lost replies, retransmit, death, writeback and delayed delivery | Before the witness, exact recorded NFS source names stay held. After qualified atomic release, admit a new inode at the old name and deliberately release/delay/replay old requests through NAS recovery cases: no old mutation may harm it. Any late effect invalidates the method, fails the target cell and leaves the provider unqualified; a fresh absence alone cannot pass. |
| Lost proof reply, request timeout, D-state/surviving worker, stale handle, permission error | No absence receipt; original lifetime exclusion and quarantine remain. Hard calls may outlive controller bounds. |
| Rename to unknown sibling, truncated/cached READDIR, cookie-verifier change | No claim-area absence proof without a complete fresh bounded check. No scan outside the managed scope and no deletion. |
| NAS restart/failover and adequate abrupt-loss namespace durability fault during/after handling | Re-established target witness and durable absence or retained refusal. Clean server/container shutdown and local fsync-only completion cannot fill a stronger fault cell. |
| All four allocation classes plus every normal-effect kind, O1/P1/dependencies, proof/resolution COMMIT and reply loss/replay | Original/foreign bytes preserved, correct cancellation, audit-first idempotence, quota accounting exact, no late effect/adoption; independent reads from the NAS confirm observations. |

**No valid NFS proof exists today.** Configuration matches, successful local
checks, two clients agreeing or a missing outgoing RPC do not substitute for this
evidence. Missing target witness, unobservable durability or unsupported class
leaves 5b blocked and the relevant job quarantined; it does not block 5a design/
implementation or falsely close its target proof. Implement the accepted 5b
provider only after this finite fixture qualification and review.

| Release input | What it supplies to R04-5b / R04-6 |
| --- | --- |
| [D01: actual mounts](RELEASE-ROADMAP.md#decisions-and-inputs-no-accidental-re-opening) | Real NAS/export/version/cache/alias/permission inventory, recorded against NMP-41R; no assumed NetApp/Isilon equivalence. |
| D02: native deployment | Intended service identity, credential/security/network profile and protected operator access; no new proxy/TLS scope. |
| D03: platform/lifecycle | Exact client kernel, persistent local state, manager and surviving-worker/exclusion profile; a container's userspace version is not its kernel. |
| D04: unproven faults | Adequate delayed-RPC, namespace-sync, restart/failover/abrupt-loss observation facility and the qualified settlement witness. Missing capability stays a named failed/not-run cell. |
| D05: predecessor/cutover | Schema-20 and audit/quarantine compatibility, retained old artifact refusal and any approved transition of existing buffered bindings without discarding custody. |

R04-5b must version its new proof encoding and test that the retained R04-5a
binary refuses unsupported proof/profile state before effects, rather than
ignoring it because both use schema 20. Migration/profile compatibility is part
of D05, not an implicit authority to rewrite a stored binding.

These are **release D01–D05**, not similarly numbered trace decisions. Preserve
R04-6 and R03/R05/R07 dependencies and the standing production/release gates.
