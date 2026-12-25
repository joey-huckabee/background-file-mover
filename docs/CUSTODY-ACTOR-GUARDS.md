# R04-5a Slice 3: native fact registry and admin actor guards

This is an implementation chunk after #166/#168, not completed Slice 3 or an
activated quarantine protocol. Persisted custody audit/quarantine rows still
refuse in `custody::validate_foundation` before startup effects. No command can
create accepted records. Full typed audit/marker validation and the remaining
actor/accounting/source-hold guards must ship together before that refusal lifts.

## Native fact references

`StateInspection::normal_custody_facts` enumerates seven typed native row-key
families: claims; every transfer attempt; manifests; legacy deletion targets;
destination deletion targets; source cleanup; deletion passes. `NormalFactKind::ALL`
is the registry. Allocation O1/P1 units retain their existing separate reader;
normal facts never receive fake allocation IDs. Registry variants select native
rows; they do not activate a persisted numeric audit-tag codec. The legacy deletion table's
kind column is retained, including historical destination kinds.

The result contains **references only**, not complete audit member records,
uncertainty verdicts, final review hashes, filesystem evidence or action permits.
Settled/Deleted/Removed rows remain references to their actual facts. A transfer
phase alone does not prove that an effect is unprovable. The later guarded review
must inspect original typed descriptors and qualify the relevant uncertainty.
Do not treat this inventory as automatic quarantine eligibility.

Each call uses a read transaction and a job/native-primary-key range, with at
most 64 returned references and one lookahead. Cursors are bound to their state instance, job and
kind; invalid bounds/cross-instance/cross-job/cross-kind cursors refuse. An unknown target kind
refuses, rather than being reinterpreted. The caller holds continuous instance/
worker exclusion across pages. There is no cross-page snapshot promise without
that exclusion. No whole-history sort or repeated full typed job load is added.
Tests cover one-row vs whole-page equivalence, all seven families, old attempts,
missing jobs, cursor isolation and query plans using the existing key ranges.

## Shared marker guard and first actor coverage

The shared marker reader decodes `Fenced` and `Resolved`; **both** prohibit normal
effects. Resolution is never a Running state. `require_normal_effects` returns a
distinct `StoreError::Quarantined`, with a nonsecret logging code. The producer
claim-error mapping treats it as 409 `recording_blocked`, non-retryable, matching
an explicit preserved job fence rather than a temporary storage error.

These entry points check inside their transaction before mutation or ordinary
replay. History clear computes eligibility first, then checks the marker before
acting on that result; the other entry points check before eligibility:

| Entry point | Guarded behavior |
| --- | --- |
| `resume_delivery` | Refuse new requests and existing resume-receipt replay. |
| `reset_missing` | Refuse new requests and existing reset-receipt replay. |
| `admin_retry` | Refuse new occurrences and existing outcome replay. |
| `deletion_preview` | Refuse source/destination manual preview. |
| `start_deletion` | Refuse new source/destination passes and existing pass replay. |
| `admin_clear` | Refuse quarantined single-job clear before the busy callback. |
| `clear_completed_history` | Skip quarantined jobs; process other eligible jobs normally. |

The checks do not rely on recording cancellation: committed jobs are covered
although `admin_cancel` skips them. Tests cover committed/uncommitted ×
Fenced/Resolved, existing valid replay receipts, fresh requests, active deletion
pass replay, unchanged rows across every refusal and an unrelated unmarked job.
Opaque test rows are injected only into an already-open unit-test owner; Store
and StateInspection must still refuse them on reopen. These are **not** accepted
records or proof of operational post-restart quarantine support.

This does not change the UUID-first audit replay requirement for the future
custody command. That command's request audit lookup still comes before loading
facts or recomputing a review. The above guards concern ordinary admin actions.

## Remaining before activation

This chunk is deliberately incomplete actor coverage. Still required:

- Complete typed persisted audit/member/marker formats, normal-effect evidence
  and shared eligibility/dependency validation.
- Startup/R04-4 continuation, claim/allocation/receipt/attach and delivery guards.
- Timer discovery, manual-delete dispatch/results, source-cleanup dispatch,
  retry/results and retention-driven deletion guards, including committed jobs.
- Derived counted-job and retained/pending-row byte predicates; original
  inventories remain untouched. No quota release is implemented here.
- Narrow claim-object/private-name fences and derived pre-quarantine NFS source
  holds, with active-permit precedence. Qualified NFS release remains disabled.
- Guarded offline commands, local absence proof and transaction/crash matrices.

The original cancellation, no-adoption/no-delete and custody checks stay in
force. No DDL or dependencies change. No trace, RC or FR status closes. Native
API/TLS and both SLES gate modes remain required for substantive Rust changes.


## Worker verification (2026-12-20, supplemental)

Both production and nfs-qualification workspace/all-test-target compilation and
Clippy `-D warnings` passed with gate SQLite flags; rustfmt and both trace checks
passed. Final x86-64 emulated store: **215 passed**, six ignored, two process-self-
exec controls excluded. This includes all five new store tests and the final
cross-instance cursor control. The producer quarantine error-mapping test passed
**1/1 in each mode**. Native API/TLS, SLES gate reports and independent review
remain coordinator work. These results qualify neither an accepted custody
record nor operational post-restart quarantine, and close no release gate.


## Review follow-up

Main #169 (`2283fcc2`) is merged into this branch without rebasing; both R17 and
flake observations are retained. History clear checks immediately after computing
eligibility: single clear refuses, batch clear skips, and neither forgets a
Fenced/Resolved marker or its audit. Mixed batches still clear ordinary jobs.
Admin response mappings explicitly return 409 `job_quarantined`, non-retryable,
for single-job quarantine refusals (user decision 2026-12-21).


Coordinator native evidence at `83e0cd16`: store 217 passed, fs 84 (87 in
qualification), TLS 40; startup showed no regression. Production API run 2
passed 194/194 after run 1's known source-space timing failure. Qualification
reported four timing failures: background multi-file commitment, parallel
delivery, sustained sender load and UUID HTTP lost-reply/permutation. Main also
shows timing failures on this host, but the UUID lost-reply failure is a new
observation requiring the coordinator's recheck; no cause is attributed or test
relaxed. No run IDs were supplied for this batch.

Review-follow-up worker verification (supplemental): both-mode workspace/all-test
compilation and Clippy `-D warnings`, rustfmt and trace checks passed. Final
x86-64 emulated store: **218 passed**, six ignored, two process-self-exec controls
excluded. The admin 409 mapping control passed **1/1 in each mode**. These
results include merged #169 and the history-clear controls; native suites and
the pending UUID lost-reply recheck remain coordinator work.


**User decision 2026-12-21 — admin quarantine vocabulary:** superseding the
earlier temporary admin code, quarantined admin actions return HTTP **409** with
`job_quarantined`, **not retryable**. The existing admin error envelope is
`{"error":"job_quarantined"}`; the shared operator response also carries
`retryable:false` and `source_paths_released:false`. Producer `recording_blocked`
behavior is unchanged. This code is in the public admin/operator vocabulary and
route registry. Preserve the job; do not automatically retry or infer new effect
permission. Guard/table activation, trace statuses and release gates are unchanged.

Decision follow-up worker verification (2026-12-22, supplemental): both-mode
workspace/all-test compilation and Clippy `-D warnings`, rustfmt, both trace
checks and the structural contract checker passed (122 fixtures, 19 operations).
Three quarantine response controls passed in each emulated build, including
actual admin bridge JSON and unchanged producer vocabulary. No native/SLES or
full OpenAPI conformance result is claimed by these checks.


**User decision 2026-12-24 — multi-job Clear and Retry:** a quarantined
occurrence is skipped and the remaining jobs are processed. Retry includes it
in `skipped_count`; multi-job admin clear returns `cleared_count` and
`skipped_count` (every selected occurrence not cleared, including quarantine).
Single-job actions still return 409 `job_quarantined`, not retryable; ordinary
single-clear success retains its existing envelope. Authentication failures and
other errors still stop the batch; this is not a storage-error retry policy.
Quarantine refusals change no job/audit facts, and skipped occurrences do not
renew session activity. This does not activate custody records or close a gate.

Batch-follow-up worker verification (2026-12-24, supplemental): both-mode
workspace/all-test compilation and Clippy `-D warnings`, rustfmt, trace checks
and the structural contract checker (123 fixtures) passed. Final x86-64 emulated
store: **219 passed**, six ignored, two self-exec controls excluded. The admin
batch response control passed **1/1 in each mode**. Native API/logging-off race,
TLS and SLES qualification remain coordinator work; no runtime quarantine or
release gate is qualified by these layered unit controls.
