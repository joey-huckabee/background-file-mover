# R04-5: operator-acknowledged allocation retirement

**Design only, for review. No command, schema change or operational action is
implemented by this PR.** Baseline: R04-3 (#159) and R04-4 (#160/#161) are on main
at `22fa254f`. The user chose option (a) on **2026-12-14** in the
[allocation design](DURABLE-ALLOCATION-DESIGN.md#scope-and-decisions).
This proposes the command, durable audit and crash behavior required before its
implementation. R04-6 exact-artifact/target qualification remains separate;
RC-06 and all eight FR gates remain open.

**Additional user answers, 2026-12-19:** quarantine covers any valid unprovable
allocation **or normal-effect** fence, not allocation-only. Cross-job source
fencing is limited to uncertain claim device/inode identities and exact private
claim names. Local source pathname reuse is immediate for different objects;
for NFS only, derive an exact source-path hold from any unresolved source-effect
fact lacking qualified release, including before quarantine. Quarantine preserves
the facts/hold. Qualified old-operation settlement can release the covered old
facts without waiting for object resolution/history clear. It is not a permanent blocklist. The
companion's kind table and crash cells define the preserved evidence and quota
release; no existing normal-effect custody check is waived.

## Accepted boundary and build order

**User decisions 2026-12-19:** cancellation-first and the offline-only command
are accepted as designed. Plan for the final NFS NAS target now, with the
[quarantine and NFS proof companion](ALLOCATION-QUARANTINE-NFS-DESIGN.md).
R04-5 is not a local-only final deliverable:

1. **R04-5a:** local absence proof plus the explicit quarantine safety valve.
   Quarantine may preserve an NFS allocation without claiming absence; the NFS
   proof provider remains disabled. This implementation can start after review.
2. **R04-5b:** implement the NFS proof provider after the companion's lab-NAS
   qualification establishes its exact mount/kernel/NAS method. No NFS proof is
   valid before that evidence exists. R04-6 owns the exact target/cell ledger.

Use an **offline, non-root, service-account command**. Acquire the existing
InstanceGuard, prove actual old-worker exit, and retain exclusion through helper
exit, writer completion and SQLite closure. Do not start daemon workers, listeners,
startup allocation continuation or payload initialization. Use the existing Store
owner for all mutations; filesystem observations run in a supervised child with
inherited custody, never on the owner or executor.

The operator handles the object outside the mover under a separately authorized
procedure. The mover never performs that handling: no unlink, rmdir, rename,
copy, adoption, permission repair or recursive search. An acknowledgement is an
operator statement, **not** a receipt, absence proof or waiver of custody checks.

Accepted **cancellation-first retirement**: the job must already have a durable
Pending/Cancelled cancellation, with no unfinished normal effect. Acknowledgement
removes only the selected allocation fence; it does not resume/retry that job.
Cancellation may settle subsequently under the existing rules. Requiring already
settled cancellation would deadlock: `settle_cancellations` deliberately refuses
while unresolved allocation rows exist. The command neither creates cancellation
nor bypasses its checks. This accepted restriction preserves the existing
preserve-files cancellation contract.
This is the allocation-retirement eligibility rule. Quarantine does not require
normal-effect settlement first; it freezes that uncertainty. The companion also
specifies explicit work cancellation for committed jobs without changing their
recorded Committed status or the ordinary recording-cancel API.

R04-5a retirement requires **trustworthy local absence** under the existing
allowed filesystem/binding rules. NFS absence remains unqualified; changed
scopes, uncertain visibility and unresolved normal custody refuse retirement.
The separate **quarantine** action can release the job's admission/history quota
without deleting its journal or claiming absence. It preserves the fence and
never resumes the job. R04-5b adds only the qualified NFS method specified in the
companion; a human statement or a local negative lookup is never that proof.

## Leftover states handled by R04-5

The command addresses only these unresolved states, subject to all apply checks:

| Leftover | R04-5 role |
| --- | --- |
| O1 Receipted + absent | After external resolution, verify absence and retire the receipt-bearing journal fact with its audit. R04-4 refuses missing receipted objects. |
| Complete P1 Prepared groups | Retire the whole group only after every selected managed name is proven absent. This includes a group whose partial creates were handled externally; no member is treated as an O1 receipt. R04-4 fences P1 groups as units. |
| R04-4-fenced dependency sets | Resolve an exact dependency-closed selection that R04-4 cannot continue, such as a selected absent ancestor with dependent pending units or a mixed O1/P1 set. Every member must meet the same absence, custody and eligibility checks; a fence label alone is not authority. |

Do not duplicate R04-4's ordinary standalone **Prepared + absent with trusted
local visibility** continuation or **Retiring + absent** metadata retirement.
Direct those cases to the existing reconciliation path, without an operator
acknowledgement. Such a member belongs in R04-5 only as part of an otherwise
unresolved dependency-closed set; it does not make an ordinary resolvable set
eligible. Present objects and uncertain visibility remain refusals, not extra
retirement states.

## Proposed retirement interface and review identity

The separate whole-job quarantine interface and accounting rules are defined in
the companion. The absence checks below apply to **retirement**, not quarantine.
Both actions share the audit-first replay rule; the command action is part of the
immutable request digest, so a quarantine acknowledgement cannot replay as a
retirement or vice versa.

These are proposed syntax examples, not runnable operating instructions:

```text
file-mover --inspect-allocations CONFIG --after LAST_MEMBER --limit 32
file-mover --acknowledge-allocations CONFIG --unit-id FIRST_ID --request-id UUID
file-mover --acknowledge-allocations CONFIG --unit-id FIRST_ID --request-id UUID \
  --confirm-review SHA256
```

Inspection retains its current SQL-only behavior. The new command defaults to
preview; `--confirm-review` is mandatory for apply. Accept at most 64 repeated
`--unit-id` arguments, each a distinct first ID of an O1 object or complete P1
chain. Reject internal P1 slots, duplicates, ranges, wildcards and unknown flags.
A selected set belongs to one job and is bounded by 64 units / 1024 physical
members, matching inspection. Cross-job sets refuse. It is all-or-nothing;
unrelated pending units stay fenced. No dashboard/producer
route or authenticated-admin privilege is added.

Preview uses guarded read-only StateInspection rather than Store::open. It
validates existing state under exclusion, but does not open payload roots, make
a database mutation or claim filesystem resolution. Guard/lifetime metadata
may change under the existing maintenance contract. It returns bounded JSON:

- instance ID, job ID, selected unit first/last IDs, kinds, original phases,
  member counts and whether a positive receipt exists;
- exact required acknowledgement: operator handled the selected allocation
  externally; mover will delete/adopt nothing; normal custody is preserved;
- named refusal reasons and `apply_eligible_metadata` (never a filesystem promise);
- request UUID and immutable `request_digest`, derived as specified below;
- versioned `review_digest` binding the complete selection,
  canonical authorization/descriptor/receipt bytes, current job/cancellation and
  relevant normal facts, current source/destination bindings and pins, and state
  instance. Include the current schema and command format version.

Use the existing canonical UUID/decimal codecs and length-prefixed SHA-256 framing.
The digest is a stale-review check, not a secret or authentication token. Include
no password, arbitrary operator text, environment, file contents or command line.
Human identity is not inferred: the audit records the effective OS UID/GID of the
service-account invocation, not a dashboard identity or proof of who used sudo.
Do not accept arbitrary paths or replacement object identities as apply authority.

For apply/recovery, after exclusion **the first check is the audit lookup by
request UUID**. Do it
before loading selected units, recomputing the preview, checking current
eligibility or starting the observation child. This requires a guarded,
read-only audit lookup before the full Store/new-request validation path; basic
argument, safe-state/schema-header and exclusion checks still apply. Validate
the selected audit's bounded typed record without requiring its retired rows to
exist in the live journal.

Compute `request_digest` only from immutable command inputs: command format,
action, state instance, request UUID, exact selection and supplied confirmation
review digest. Preview reports this proposed apply digest using the review it
just generated. Replay derives it from the immutable apply inputs, without the
old pending rows or current eligibility.
On an audit hit, compare this digest and the supplied review digest directly
against the stored request and review digests. Exact match returns the recorded
outcome immediately; either mismatch refuses. **Never recompute the preview for
a replay.** Later cancellation, normal facts or absent old allocation rows cannot
invalidate an already committed outcome. Replay describes the historical commit,
not current filesystem absence, and performs no observation or retirement.

On an audit miss, load the selection. If any requested unit is no longer tracked,
return the distinct outcome **`no_longer_tracked_outcome_unknown` — "no longer
tracked; outcome unknown"** before new eligibility/proof work. In particular,
this is the response after history clear removed both the audit and selected
rows. Do not infer success, rollback or that clear definitely caused the missing
records; do not reconstruct a tombstone or repeat the operation on new IDs.
If all selected units remain, validate state and recompute the review for this
new operation. Changed facts, instance, selection, cancellation or binding
require a new preview. A preview cannot authorize a later unknown object at the
same name.

## Apply checks: all before metadata retirement

1. Validate arguments/config and safe existing state/schema header; refuse root,
   initialized-on-demand state, unsafe state paths, a live daemon or surviving
   old worker. After exclusion, look up the request UUID first as above, before
   loading units or any eligibility/observation work. Return exact audit replay,
   digest conflict or, after a miss and missing units, the distinct unknown
   outcome. Only a new operation continues to full state validation; corrupt or
   migration-required data refuses. Keep guard descriptions until actual exit.
2. Load the complete selected O1/P1 units in one serialized owner snapshot;
   decode/count/linkage validate them exactly as R04-4. Attached rows are not
   eligible. A P1 chain is indivisible even if only some creates ran before death.
3. Require cancellation requested, not committed output, and no unfinished claim
   intent, uncertain transfer/publication, manifest write/publication, deletion or
   cleanup effect involving the selected scope. Existing normal facts remain
   authoritative. Unresolved normal effects may be quarantined without settling
   them first, but this allocation-retirement path may not erase them. Any later
   normal-effect resolution must pass the original kind-specific custody checks
   through the companion's observation-only resolution procedure. Use shared typed predicates, not
   a new weaker interpretation of phase numbers.
4. Require a dependency-closed selection. A retained allocation or normal fact
   cannot depend on a directory being retired. Include dependent pending units
   or refuse with their first IDs; never silently expand the reviewed set.
   Normal/Attached references cannot be included to evade this rule. If closure
   exceeds the bound, resolve independent leaves in separate reviewed commands;
   an indivisible oversized dependency set remains fenced rather than truncating.
5. Acquire fresh source and destination binding/marker/lock authority for each
   applicable scope. Compare stored pins and instance; an operator statement may
   not override a replaced root, parent, namespace, marker, mount or permission.
6. In a supervised **observation-only** child, prove reliable local absence for
   every selected name. Traverse canonical descriptor components with no-follow,
   owned same-device directory FDs; source FileSpec is not the journal grammar.
   If a selected child parent is itself absent, prove the first missing component
   from a positively pinned existing ancestor, and bind that result to the entire
   selected dependency graph. Missing ancestor authority or any unselected
   dependency refuses. This is a new proof path to test, not an existing capability
   of R04-4's immediate-parent probe.
7. Present objects always refuse, including matching empty Receipted/Retiring
   areas and our possible Prepared children. Never attach them, manufacture a
   receipt or repeat rmdir. For positively receipted claim areas, retain R04-4's
   flat-namespace renamed-inode check: a renamed receipt still in that managed
   namespace refuses. Do not discover or claim ownership of arbitrary external
   content. Any external relocation/disposition is the operator's responsibility;
   acknowledgement proves neither destruction nor global inode absence.
8. Sync the positively held existing namespace/parents/root as required to make
   local absence durable, then recheck binding, pins, modes, names and exclusion.
   No files are created or removed. Errors, timeout, lost helper reply, unqualified NFS,
   changing observation or uncertain durability leave every row fenced. Hold
   scope custody and the completed proof until the owner transaction completes.
9. In the writer transaction re-read exact rows, dependencies, cancellation,
   normal facts and the review identity. Any intervening change rolls back.
   Insert the audit and retire all selected journal rows atomically. No claim,
   transfer, manifest, removal receipt, reservation-table or cancellation fact
   is rewritten to force eligibility. Deleting pending allocation rows does
   release their derived admission-byte charges, as specified below. Allocation
   IDs are never reused.

The observation protocol binds each result to the request UUID, review digest,
complete unit/member digest, current maintenance epoch and live scope pins. It
accepts no caller-supplied proof. Keep the existing 393216-byte request and
32768-byte reply ceilings; split only at independent proof-group boundaries,
never within a P1 group or a selected missing-ancestor dependency. If a proof
cannot fit, refuse rather than truncate it. Retain all needed guard FDs until
commit, and refuse before probing if FD/resource limits cannot support the set.
A renamed-claim search is flat and bounded (proposed cap: 4096 entries); an
incomplete scan cannot establish absence and must refuse. No broad tree walk.

This proof uses the existing cooperative-account/marker model, not protection
against a malicious same-UID process or an unbounded remote cache. A failed check
is a preserved fence, not evidence that the operator did anything wrong.

```mermaid
sequenceDiagram
    participant O as Operator command
    participant G as Instance and scope guards
    participant P as Observation child
    participant W as Serialized Store owner
    O->>G: Exclude daemon and actual old workers
    O->>W: First look up request UUID; compare stored digests
    alt Exact audit replay
        W-->>O: Recorded outcome; no preview or observation
    else Audit miss
        O->>W: Load complete units or return no-longer-tracked unknown
        O->>W: Validate new-operation eligibility and review identity
        O->>P: Inspect selected graph under inherited custody
        P-->>O: Reliable local absence, sync and recheck proof
        O->>W: Revalidate; audit INSERT + pending DELETE in one transaction
        W-->>O: COMMIT outcome or uncertain acknowledgement
        O->>W: Re-read by UUID and stored digests before reporting success
    end
    O-->>G: Release only after child exit and SQLite closure
```

## Proposed durable facts and compatibility

Recommend **schema 20**, with a guarded offline 19→20 migration and fresh-state
creation; normal startup never migrates. The custody audit, work-stop and quarantine facts change validation and clear
semantics, so adding an ignored table to schema 19 is unsafe. Schema-19 binaries
must refuse 20 before effects. Extend the existing verified-backup migration chain,
rollback/cut tests and predecessor refusal test. Valid O1/P1 pending and Retiring
rows migrate unchanged with an empty audit, never as invented acknowledgements;
corruption refuses before schema effects. No operational migration is performed
by this design PR.

| Table | Proposed fields and invariants |
| --- | --- |
| `custody_resolution_sequence` | Singleton and positive `next_id`. Operation IDs advance in the transaction and are never reused, including after history clear. |
| `custody_resolution_audit` | Positive operation ID; unique canonical request UUID; action (`retire`, `quarantine`, `resolve_quarantine`, `settle_paths`); request/review digests and format version; job FK; state instance; effective UID/GID; nonnegative time; typed reason/outcome; unit/member counts and before/after counted jobs/source/destination admission charges. No free-form operator message. Retirement outcomes distinguish qualified local and NFS proofs; quarantine outcome is `quarantined_preserved_unproven`, never an absence outcome. |
| `custody_resolution_members` | Operation FK plus typed fact kind/key form the key. Allocation members carry a real allocation ID, first/last IDs and slot/count, exact authorization/descriptor/phase/receipt, and indivisible P1 grouping. Normal members carry canonical job/file/attempt/pass keys and original intent/phase/identity/hash/result facts, with no fake allocation ID or allocation phase. Evidence/proof is action-specific. Quarantine snapshots can appear in later resolution audits; an allocation is retired only once. Quarantine itself has no outcome/absence proof. |
| `job_quarantines` | One marker per job, with originating quarantine operation FK, snapshot/scope digests, state `Fenced` or `Resolved`, and optional resolution operation FK. Both states stay excluded from admission/history quotas until eligible history clear. Authoritative journal and normal facts remain intact, including normal-effect-only jobs with no allocation rows. See companion for invariants and indexes. |
| `quarantine_work_cancellations` | Job key with a deferred FK to its quarantine marker, the same operation/audit reference, typed eligible-fence/work-stop reason, effective actor and time. Insert only with committed-job quarantine in the same transaction after its fence preview/confirmation; no independently committed stop or standalone command. Never reclassifies Committed status. Actors check quarantine independently of recording cancellation; clear removes this row with eligible history. |
| `quarantine_claim_fences` | Validated indexed projection of the originating uncertainty snapshot: only known uncertain claim device/inode identities and exact private claim names from unresolved claim facts. This identity projection has no producer pathname/prefix keys; the distinct temporary NFS path set is below. Retain through Resolved until clear; do not populate it with every known source object merely because another effect is uncertain. |
| `unresolved_nfs_source_effects` / `source_path_holds` | Derived views/shared queries over original unresolved claim intents/allocations, source-cleanup and source-deletion facts, mapped to exact recorded source paths. Subtract only validated, fact-bound qualified release coverage. No quarantine prerequisite, stored held bit or write at uncertainty/fence time; pre-existing unresolved facts participate immediately. |
| `source_path_releases` | Immutable `settle_paths` audit reference, originating job/scope, typed source-effect key/digest/epoch and complete covered source-path/request set. Qualified audit and coverage insert atomically; a new/uncovered fact or another job's fact is never suppressed. Releasing frozen quarantined work changes no original phase or quota; eligible clear removes coverage with resolved history. |
| `reservations` / `active_source_reservations` | Preserve existing per-job/file reservation facts under a job/file key, with original root/path fields indexed. Separate active path permits retain the current unique root/path key and reference those facts. Quarantine atomically releases only its active permits, never the preserved facts. The derived NFS hold remains independent and still blocks while an unresolved source effect lacks release. See companion for guarded schema-20 rekey/migration and invariant tests. |

Use canonical bounded codecs for request and proof; reject unknown versions,
fields, phases, duplicate/missing slots, mixed jobs/instances, forged digests,
noncanonical paths and illegal receipt/phase combinations. An acknowledgement is
not inserted into `allocation_intents` as phase Attached or as a fake Retiring
receipt. Original phase and original worker epoch are audit evidence, not renewed
effect authorization. The new observation worker uses the current maintenance
lifetime/authorization; it must not pass an old epoch off as a live worker.

One immediate owner transaction inserts header/members, deletes exactly the
reviewed pending rows and advances the operation sequence. Verify exact affected
row counts and post-state; rollback preserves all pending rows. A retired ID
must not remain in the active journal; quarantine snapshots deliberately retain
the matching active rows until a later evidenced retirement. Validate the
allocation sequence against live and retained retired IDs; never reset its high-water
mark when either set is cleared. Normal source/transfer facts and rows in the
reservation table remain intact, but the deleted allocation rows release derived
pending admission capacity. A lost acknowledgement is resolved by the first audit
lookup on the same owner or a later guarded reopen, never by loading now-deleted
units or blindly repeating retirement as a new request.

### Accounting and externally relocated objects

[retention.rs](../rust/crates/mover-store/src/retention.rs) derives pending charges
from live allocation rows: claim **kind 0 / phases 0, 1, 3** contributes the
observed source size, and payload **kind 2 / phases 0, 1** contributes the claimed
size via the claims join. Directory and manifest rows add no payload bytes.
Retiring those rows therefore reduces the corresponding admission-byte totals;
archiving them in the audit must not keep charging them as pending allocations.
Normal retained claims/transfers and unrelated allocations keep their charges.
Record the before/after pending-byte values in the same retirement transaction.
Quota counts and byte totals are derived from the live facts/predicates, never stored
as authoritative mutable counters. Audit before/after values are historical
evidence only; replay or restart must not use them to restore/decrement capacity.
This is a release of mover admission accounting, not proof of freed disk space.
Quarantine instead excludes the whole work-cancelled job from quota accounting while
retaining these live rows and their custody facts; its separate accounting view
and exact before/after tests are specified in the companion. Never subtract a
quarantined job's charges a second time when it is later retired.

**Same-filesystem external relocation is accepted** when the selected managed
names are reliably absent and all other checks pass: the operator may have moved
the objects outside the managed scope on the same filesystem. Their bytes can
still occupy that filesystem even though mover pending charges fall. Do not
require cross-filesystem relocation or physical deletion, and do not claim the
mover freed those bytes. A renamed receipted claim still inside the checked
managed namespace continues to refuse under the existing rule. The operator,
not the mover, handles the external object; it is never adopted or deleted here.

**User accepted 2026-12-19:** delete the retirement audit with job history, as
specified below. This retention choice is settled; it does not approve the
command implementation. Cancellation-first/offline are also accepted; NFS proof
validity still requires the companion's lab-NAS evidence.

**Group-50 history clear still forgets all job linkage/results.** Keep this audit
only while the job is tracked; successful eligible clear deletes its members and
header in the same clear transaction as the other job facts. Unresolved
quarantine blocks history clear, while consuming no admission/history quota
slot; quarantine is not group-50 forgetting. After resolution, eligible clear
removes the quarantine marker and every linked resolution audit atomically.
Pending uncertainty continues to block clear. Do not keep a permanent UUID/job/path tombstone or rebuild
cleared history from this audit. Preserve only identity-free sequence high-water
marks. A cleared audit cannot supply replay evidence: the audit miss plus missing
selected units returns `no_longer_tracked_outcome_unknown`, never replay success
or presumed rollback. A stale request/review may not target newly allocated IDs
after clear. Offline JSON output is not an additional mover-owned permanent
audit database.

Read-only inspection gains a separately paged retirement-audit view, not a merge
of pending rows and retired rows. Output reports the recorded acknowledgement
and proof time, never claims the filesystem is still absent now. Default output
omits raw binding/receipt strings and full proof bodies; existing local pending
inspection scope remains unchanged. Do not print audit contents to the service
log. Validators must inspect the audit without repeated per-file typed job loads;
empty-audit startup remains an indexed fast path. Preserve #140/#142 performance.

## Interruption and refusal matrix

| Boundary or input | Required outcome |
| --- | --- |
| Preview only, invalid review, root, corrupt state, active daemon/worker | No retirement/audit/sequence or payload change; actual exclusion is never bypassed. |
| Operator handled nothing; object still present or renamed claim inode still in namespace | Refuse; preserve object and entire selection. Acknowledgement is insufficient. |
| Unqualified NFS lookup, replaced scope, cross-device/symlink path, uncertain parent, extra dependency | Refuse retirement; no partial retirement. The separate quarantine action preserves the facts. Only the companion's qualified 5b provider may supply NFS proof. |
| Death after absence observation, during sync/recheck or before owner command | Old pending rows remain; new apply requires fresh proof and guards. |
| Writer before/after audit insert or after any selected delete, before COMMIT | Transaction rollback restores complete O1/P1 groups and audit/sequence pre-state. |
| COMMIT applied, reply withheld; process death before result | First UUID lookup finds the audit despite missing live units. Compare stored request/review digests, return the recorded fact, and run no preview, eligibility check or child. A differing digest refuses before all of them. |
| Concurrent queued metadata/cancellation change before transaction | Re-read mismatch refuses; never trust preview-only eligibility. |
| SQL, disk-full, helper error, malformed proof or lost reply | Preserve fence unless authoritative committed audit proves retirement. Distinguish refusal, commit applied and outcome unknown. |
| Restart after acknowledgement | Cancellation remains; no automatic retry/adoption/copy/publication. Other pending units still fence the job. Normal safe settlement is separate. |
| History clear rollback after audit-member/header deletes | All job/audit facts restored. Successful clear forgets linkage; IDs stay consumed; reopen validates. A later replay returns `no_longer_tracked_outcome_unknown`, not success or presumed rollback. |
| External same-filesystem relocation, then retirement | Preserved external object still occupies space; pending admission charges fall by the exact retired claim/payload contribution, while normal/unrelated charges stay unchanged. Rollback changes no charge; exact replay releases nothing twice. |

## Implementation acceptance, after design review

- Store tests cover every refusal and commit cut above, exact request replay vs
  conflict, complete P1 groups, dependency closure, receipt preservation, multiple
  independently fenced jobs, reservation invariants and group-50 clear rollback.
  Pin replay ordering: after COMMIT/reply loss the selected live rows are absent;
  exact replay succeeds from the stored digests even if current eligibility has
  changed, with zero preview recomputations and zero observation-child starts.
  Digest conflicts refuse at the same first lookup. After audit removal by clear,
  assert the distinct no-longer-tracked/unknown outcome with no reconstruction.
- Pin retention/admission before and after retirement for each charged claim
  phase (0/1/3) and payload phase (0/1), including a complete P1 payload group.
  Use a same-filesystem external relocation with the external inode/bytes
  preserved. Assert the exact pending-byte decrease, unchanged normal and unrelated
  charges/reservation-table rows, and matching audit values; audit history must
  not re-charge the retired bytes. Test rollback before COMMIT, lost reply and
  exact replay (no double release), plus an admission boundary whose result
  changes by precisely that released charge. Do not equate this to more free
  filesystem blocks or alter the pending capacity formula.
- Filesystem/API qualification cells cover all four allocation classes and both
  O1/P1 encodings: present/absent/renamed/replaced objects, absent selected parents,
  failed fsync, helper death/reply loss, symlink/mount/pin/epoch changes and real
  old-worker exclusion. Plant foreign data and producer-reused names; verify bytes,
  inode/ownership facts and no destructive syscall. Observe actual effect ordering,
  not only seeded metadata. In 5a, NFS absence must refuse in qualification as
  well. In 5b, only the companion's lab-NAS-qualified tuple/method may pass;
  every other NFS profile remains a refusal.
- Test preview/no-confirmation as no mutation; invalid/unknown flags and oversized
  selections; root refusal; secret/path-safe diagnostics; bounded audit paging.
  Cancellation/clear/retry cannot skip a fence or reconstruct retired/cleared work.
- Migration tests prove 19→20 snapshot preservation and corruption refusal, every
  transaction cut, old-binary refusal, fresh schema and clear/sequence behavior.
- Before/after READ_STARTUP 10K×256, settled-history discovery/scope/accept numbers,
  nested latency and full parallel sustained-load/API runs retain current bounds.
  Empty audit must add no history scan. Both SLES modes, full Store/fs/API/TLS,
  fmt/clippy and independent review remain required. The known qualification
  Retiring-stop failure is **1/25, unattributed**; any recurrence is stop-blocking.
  User decision 2026-12-19 also blocks release until the existing failure is
  explained: R04-6 exit requires **"stop failure attributed"**, even without
  recurrence. This command's tests do not waive that criterion.
- R04-6 records exact executable/schema/profile/cell evidence. Passing local
  acknowledgement tests alone does not close RC-06, NFS authority or an FR gate.

Implementation follows the reviewed R04-5a then R04-5b order above, in separate
PRs. R04-5b has no valid proof or implementation eligibility before its lab-NAS
evidence is reviewed. No new crates,
filesystem repair tool, authenticated HTTP mutation, production operation,
production NFS/source-deletion enablement or release is added here.
