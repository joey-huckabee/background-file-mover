# R04-5a slice 3: dormant claim-object and private-name guards

This chunk implements the claim writer checks within item 1, not quota/source
accounting or activation. Foundation validation still refuses persisted markers;
no command creates accepted records. No schema-20 DDL change or successful marker
restart is introduced. Synthetic test projections are not accepted custody proof.

A projection's claim source_scope uses `claim-root-v1:<device>:<inode>`, canonical
unsigned decimals from the original validated source-root identity. Mutable
size/mtime, directory prefixes and old source pathname strings are not scope
keys. Private-name keys use the exact source-root-relative `.file-mover/job-file`
name. Object keys use canonical source device/inode. The future typed projection
builder/validator must reproduce these keys from original immutable authority,
never a current same-name object. This is not NFS settlement/absence proof.

Both keys are checked by indexed EXISTS queries before claim-allocation prepare
and at begin_claim_in, inside existing immediate transactions. This also protects
separate/fused attach calls that invoke begin_claim_in. Fences remain effective
for both Fenced and Resolved; only later proof-backed history clear removes them.
No foreign content is adopted/deleted, no source path prefix is blocked and no
old reservation fact is released. Normal authority/link/size/custody checks remain.

SourceObjectFenced is a dedicated store error with log code
store_source_object_fenced. Claim responses map it to 409 recording_blocked,
retryable=false, source_paths_released=false. Timer errors retain logging-only
handling. This is distinct from an active-permit conflict or missing own permit.

Controls inject opaque post-open projections, assert whole retained-row equality
on refusal, cover both marker states and both identity/name matches, and allow a
different inode at the same local source pathname after ordinary admission.
Allocation preparation is refused without journal/sequence changes. Persisted
restart acceptance remains disabled until typed validation and all guards ship.

The queries use quarantine_objects/quarantine_names; they add no writer commands,
commits, startup scans or per-retained-job reconstruction. Native load/performance
and both SLES gates still require coordinator evidence. Source accounting, derived
quota exclusions, NFS source holds, typed persisted validation and successful
accepted-marker restart remain open. Activation stays OFF.

The #192 optional nit is included: a test builds a real slow_stop line using the
actual thread_snapshot and io_pressure formatters and requires the shared replay
parser to accept it. Unreadable proc metadata remains permitted by the existing
safe unavailable grammar. No slow-stop threshold or warning policy changes.

Worker checks: store-lib **242 passed, 6 ignored**; HTTP mapping **1/1**;
real formatter/parser control **1/1 per build**; qualification-workspace cross-job
controls **2/2**; production/qualification workspace all-test-target compile and
Clippy passed. Fmt, diff and both trace checks passed. Ignored benchmarks are
not passes; full native/SLES/load/performance remain coordinator evidence.
