# R04-5a slice 3: active permits at claim-intent insertion

This bounded prerequisite closes the **fresh claim writer active-permit check**
within item 1, not item 1 as a whole. Record activation remains OFF. No schema-20
DDL, command, accepted marker or quota-release policy is added.

Admission already tests active source permits before later custody holds. A fresh
claim now independently requires an exact active_source_reservations row for its
job, file, source-root ID and canonical source-relative name, inside the existing
immediate writer transaction, before inserting the claim intent. Preserved
reservation facts alone are insufficient authority after a future quarantine
releases its active permit. Failure returns SourcePermitMissing, preserving the claim
and reservation ledgers. This does not authorize any source filesystem effect.

Existing exact claim-intent replay remains unchanged: completed handoffs release
all reservations/active permits, so replay cannot require a released permit.
The existing job-marker guard still precedes this check and blocks quarantined
jobs, including existing intents. Mismatched existing intents still refuse.

Tests synthesize missing and mismatched permits through the serialized owner;
neither case inserts a claim or removes preserved reservation facts. A completed
whole-set handoff then replays without its released permits. These fixtures are
not accepted quarantine records. The first test run exposed a fixture-size error
(the second legacy file requires u64::MAX); the fixture was corrected without
changing the existing validation.

The added lookup uses the existing unique (job_id,file_index) index. No startup
scan, per-history-row lookup or extra writer command/commit is introduced.
Native API/TLS, sustained load and both SLES gates remain required.

Still open in item 1: cross-job uncertain device/inode and exact private-name
fences, source accounting and quarantine exclusion predicates, derived NFS source
holds. Local pathname reuse must remain allowed for different objects once the
old active permit is legitimately released. Typed persisted validation and a
successful accepted-marker daemon restart remain later items; this PR does not
relax the foundation's refusal of persisted markers. Schema-20 freeze rule stays
in force: after any first persistent-state qualification/RC run, DDL changes need
schema 21 and guarded migration.

Worker verification: store-lib **239 passed, 6 ignored**; workspace/all-test-target
compile and Clippy `-D warnings` passed in production and qualification modes.
Fmt, diff and both trace checks passed. Ignored measurements are not passed;
no native API/TLS/SLES or sustained-load result is claimed here.


## Review correction: permanent missing-permit refusal

SourcePermitMissing is distinct from admission's SourceReserved (another job's
active path conflict). Its log code is store_source_permit_missing; producer
claim_error maps it to HTTP 409 recording_blocked, retryable=false, with the job
ID and source_paths_released=false. A unit control pins that response. Timer
retry's claim error branch only logs the diagnostic; it neither requests daemon
failure nor converts the error to admission success. Future timer opportunities
remain governed by existing retry scheduling; this PR adds no permanent timer
state or retry policy.

Refusal controls compare retained_table_rows before/after. Both separate and
fused receipt/attach routes propagate SourcePermitMissing and roll back their
entire transaction; it is not a Cancelled/AdmissionFull savepoint outcome. Fused
receipt writes therefore do not leak a committed receipt on this error. Positive
previously committed receipts remain unchanged. Record activation stays OFF.

Review rework worker checks: store-lib **240 passed, 6 ignored**; missing-permit
HTTP control **1/1**; production/qualification workspace all-test-target compile
and Clippy passed. Fmt, diff and both trace checks passed. Native reruns remain
coordinator work; no stop-flake attribution or activation change is claimed.
