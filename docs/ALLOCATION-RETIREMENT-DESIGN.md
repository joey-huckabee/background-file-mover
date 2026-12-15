# R04-5: operator-acknowledged allocation retirement

**Design only, for review. No command, schema change or operational action is
implemented by this PR.** Baseline: R04-3 (#159) and R04-4 (#160/#161) are on main
at `22fa254f`. The user chose option (a) on **2026-12-14** in the
[allocation design](DURABLE-ALLOCATION-DESIGN.md#scope-and-decisions).
This proposes the command, durable audit and crash behavior required before its
implementation. R04-6 exact-artifact/target qualification remains separate;
RC-06 and all eight FR gates remain open.

## Recommended boundary

Provide an **offline, non-root, service-account command**. Acquire the existing
InstanceGuard, prove actual old-worker exit, and retain exclusion through helper
exit, writer completion and SQLite closure. Do not start daemon workers, listeners,
startup allocation continuation or payload initialization. Use the existing Store
owner for all mutations; filesystem observations run in a supervised child with
inherited custody, never on the owner or executor.

The operator handles the object outside the mover under a separately authorized
procedure. The mover never performs that handling: no unlink, rmdir, rename,
copy, adoption, permission repair or recursive search. An acknowledgement is an
operator statement, **not** a receipt, absence proof or waiver of custody checks.

Recommend **cancellation-first retirement**: the job must already have a durable
Pending/Cancelled cancellation, with no unfinished normal effect. Acknowledgement
removes only the selected allocation fence; it does not resume/retry that job.
Cancellation may settle subsequently under the existing rules. Requiring already
settled cancellation would deadlock: `settle_cancellations` deliberately refuses
while unresolved allocation rows exist. The command neither creates cancellation
nor bypasses its checks. This is a proposed command restriction for review, not a
change to the approved preserve-files cancellation contract.

Initial apply support is limited to **trustworthy local absence**, under the
existing allowed filesystem/binding rules. NFS negative lookups, changed scopes,
unobservable outcomes and unresolved normal custody refuse. Qualification builds
must not turn NFS absence into a valid proof. A later remote proof requires its
own reviewed target guarantee and evidence; human acknowledgement alone cannot
supply it. A fence without such proof remains a documented availability limit.

## Proposed interface and review identity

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
- request UUID and versioned `review_digest` binding the complete selection,
  canonical authorization/descriptor/receipt bytes, current job/cancellation and
  relevant normal facts, current source/destination bindings and pins, and state
  instance. Include the current schema and command format version.

Use the existing canonical UUID/decimal codecs and length-prefixed SHA-256 framing.
The digest is a stale-review check, not a secret or authentication token. Include
no password, arbitrary operator text, environment, file contents or command line.
Human identity is not inferred: the audit records the effective OS UID/GID of the
service-account invocation, not a dashboard identity or proof of who used sudo.
Do not accept arbitrary paths or replacement object identities as apply authority.

Apply recomputes the review under fresh exclusion. Changed facts, a different
instance, selection, cancellation or binding require a new preview. A preview
cannot authorize a later unknown object at the same name. Before accepting a
request UUID already present in the audit, compare the full canonical request
identity; exact replay returns the recorded outcome, differing input refuses.

## Apply checks: all before metadata retirement

1. Validate config and existing schema/state. Refuse root, initialized-on-demand
   state, migration-required/corrupt data, unsafe state paths, a live daemon or
   surviving old worker. Keep all inherited guard descriptions until actual exit.
2. Load the complete selected O1/P1 units in one serialized owner snapshot;
   decode/count/linkage validate them exactly as R04-4. Attached rows are not
   eligible. A P1 chain is indivisible even if only some creates ran before death.
3. Require cancellation requested, not committed output, and no unfinished claim
   intent, uncertain transfer/publication, manifest write/publication, deletion or
   cleanup effect involving the selected scope. Existing normal facts remain
   authoritative. An unresolved normal effect must use its existing reconciliation
   path first; acknowledgement never erases it. Use shared typed predicates, not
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
   No files are created or removed. Errors, timeout, lost helper reply, NFS,
   changing observation or uncertain durability leave every row fenced. Hold
   scope custody and the completed proof until the owner transaction completes.
9. In the writer transaction re-read exact rows, dependencies, cancellation,
   normal facts and the review identity. Any intervening change rolls back.
   Insert the audit and retire all selected journal rows atomically. No claim,
   transfer, manifest, removal receipt, reservation, accounting or cancellation
   fact is rewritten to force eligibility. Allocation IDs are never reused.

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
    O->>W: Read complete units and verify review identity
    O->>P: Inspect selected graph under inherited custody
    P-->>O: Reliable local absence, sync and recheck proof
    O->>W: Revalidate; audit INSERT + pending DELETE in one transaction
    W-->>O: COMMIT outcome or uncertain acknowledgement
    O->>W: Re-read by request UUID before reporting success
    O-->>G: Release only after child exit and SQLite closure
```

## Proposed durable facts and compatibility

Recommend **schema 20**, with a guarded offline 19→20 migration and fresh-state
creation; normal startup never migrates. The audit changes validation and clear
semantics, so adding an ignored table to schema 19 is unsafe. Schema-19 binaries
must refuse 20 before effects. Extend the existing verified-backup migration chain,
rollback/cut tests and predecessor refusal test. Valid O1/P1 pending and Retiring
rows migrate unchanged with an empty audit, never as invented acknowledgements;
corruption refuses before schema effects. No operational migration is performed
by this design PR.

| Table | Proposed fields and invariants |
| --- | --- |
| `allocation_retirement_sequence` | Singleton and positive `next_id`. Operation IDs advance in the transaction and are never reused, including after history clear. |
| `allocation_retirements` | Positive retirement ID; unique canonical request UUID; request/review digests and format version; job FK; state instance; effective UID/GID; nonnegative acknowledgement time; fixed reason `operator_external_resolution`; fixed outcome `retired_after_local_absence`; unit/member counts. No free-form operator message. |
| `allocation_retirement_members` | Retirement FK; globally unique original allocation ID; unit first/last IDs, slot/count; exact original authorization, descriptor, phase and optional receipt; versioned absence-proof encoding with current root/ancestor/namespace pins, relative scope and sync/recheck result. O1 one member; P1 full contiguous validated group. |

Use canonical bounded codecs for request and proof; reject unknown versions,
fields, phases, duplicate/missing slots, mixed jobs/instances, forged digests,
noncanonical paths and illegal receipt/phase combinations. An acknowledgement is
not inserted into `allocation_intents` as phase Attached or as a fake Retiring
receipt. Original phase and original worker epoch are audit evidence, not renewed
effect authorization. The new observation worker uses the current maintenance
lifetime/authorization; it must not pass an old epoch off as a live worker.

One immediate owner transaction inserts header/members, deletes exactly the
reviewed pending rows and advances the operation sequence. Verify exact affected
row counts and post-state; rollback preserves all pending rows. At commit no ID
may appear in both active journal and retirement members. Validate the allocation
sequence against both live and retained retired IDs; never reset its high-water
mark when either set is cleared. No source/reservation inventory is released by
this transaction. A lost acknowledgement is resolved on the same owner or by a
later guarded reopen, never by blindly repeating the retirement as a new request.

**Group-50 history clear still forgets all job linkage/results.** Keep this audit
only while the job is tracked; successful eligible clear deletes its members and
header in the same clear transaction as the other job facts. Pending uncertainty
continues to block clear. Do not keep a permanent UUID/job/path tombstone or rebuild
cleared history from this audit. Preserve only identity-free sequence high-water
marks. A cleared audit cannot supply replay evidence; a stale request/review may
not target newly allocated IDs after clear. Offline JSON output is not an
additional mover-owned permanent audit database.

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
| NFS negative lookup, replaced scope, cross-device/symlink path, uncertain parent, extra dependency | Refuse, no partial retirement. Test P1 own children without adopting them. |
| Death after absence observation, during sync/recheck or before owner command | Old pending rows remain; new apply requires fresh proof and guards. |
| Writer before/after audit insert or after any selected delete, before COMMIT | Transaction rollback restores complete O1/P1 groups and audit/sequence pre-state. |
| COMMIT applied, reply withheld; process death before result | Durable audit exists, selected rows are gone, sequences advanced; exact UUID replay returns that fact without new effects. |
| Concurrent queued metadata/cancellation change before transaction | Re-read mismatch refuses; never trust preview-only eligibility. |
| SQL, disk-full, helper error, malformed proof or lost reply | Preserve fence unless authoritative committed audit proves retirement. Distinguish refusal, commit applied and outcome unknown. |
| Restart after acknowledgement | Cancellation remains; no automatic retry/adoption/copy/publication. Other pending units still fence the job. Normal safe settlement is separate. |
| History clear rollback after audit-member/header deletes | All job/audit facts restored. Successful clear forgets linkage; IDs stay consumed; reopen validates. |

## Implementation acceptance, after design review

- Store tests cover every refusal and commit cut above, exact request replay vs
  conflict, complete P1 groups, dependency closure, receipt preservation, multiple
  independently fenced jobs, reservation invariants and group-50 clear rollback.
- Filesystem/API qualification cells cover all four allocation classes and both
  O1/P1 encodings: present/absent/renamed/replaced objects, absent selected parents,
  failed fsync, helper death/reply loss, symlink/mount/pin/epoch changes and real
  old-worker exclusion. Plant foreign data and producer-reused names; verify bytes,
  inode/ownership facts and no destructive syscall. Observe actual effect ordering,
  not only seeded metadata. NFS absence must refuse in qualification as well.
- Test preview/no-confirmation as no mutation; invalid/unknown flags and oversized
  selections; root refusal; secret/path-safe diagnostics; bounded audit paging.
  Cancellation/clear/retry cannot skip a fence or reconstruct retired/cleared work.
- Migration tests prove 19→20 snapshot preservation and corruption refusal, every
  transaction cut, old-binary refusal, fresh schema and clear/sequence behavior.
- Before/after READ_STARTUP 10K×256, settled-history discovery/scope/accept numbers,
  nested latency and full parallel sustained-load/API runs retain current bounds.
  Empty audit must add no history scan. Both SLES modes, full Store/fs/API/TLS,
  fmt/clippy and independent review remain required. The known qualification
  Retiring-stop failure is **1/25, unattributed**; any recurrence is stop-blocking
  until attributed, not waived by this command's tests.
- R04-6 records exact executable/schema/profile/cell evidence. Passing local
  acknowledgement tests alone does not close RC-06, NFS authority or an FR gate.

Implementation follows a reviewed design, in its own PR. No new crates,
filesystem repair tool, authenticated HTTP mutation, production operation,
production NFS/source-deletion enablement or release is added here.
