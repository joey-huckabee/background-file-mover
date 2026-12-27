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

## User decision 2026-12-26: birth time disambiguates inode reuse

Claim source observation now requests statx BTIME through the already-open file
FD (EMPTY_PATH), using existing rustix, only after fstatfs on that same FD
matches the approved immutable-btime allowlist: ext4 0xEF53, xfs 0x58465342,
btrfs 0x9123683E and tmpfs 0x01021994 (included for tests). A masked timestamp
on those filesystems is recorded as signed seconds/nanoseconds. NFS, CIFS/SMB,
NTFS and all unknown types always record None even when BTIME is reported.
Failure/unavailable mask also records None. This adds no crate or newer glibc
symbol. Lab-NAS birth-time trust is explicitly out of scope.

ObjectIdentity version 1 bytes remain unchanged for None/legacy observations.
Version 2 appends birth seconds/nanoseconds; the decoder accepts both canonical
forms and rejects invalid nanoseconds. The encoded version records which mode
applies. Claim-source capture carries this identity into the durable claim and
allocation descriptor; directory and payload identity codecs remain in legacy
mode unless explicitly observed otherwise. Existing custody fields still match;
when either birth timestamp is unavailable, comparison conservatively retains
all prior observation checks. Known differing birth timestamps refuse custody.

Schema 20 quarantine_claim_fences adds nullable birth_time, canonical seconds:nanos
for object projections; NULL records dev/inode fallback. Private-name rows cannot
have birth time. Both known and different timestamps permit an otherwise matching
inode at claim admission; equal timestamps or either NULL refuse. Exact private
names remain fenced regardless of birth time. The future typed projection
validator must derive the value from the immutable claim observation, validate
canonical encoding, and preserve None for legacy facts. It must not upgrade old
facts using a current pathname. Foundation validation still rejects all persisted
markers: this does not activate records or accept malformed projection data.

The DDL change is within the approved pre-persistent-state schema-20 window.
After the first persistent lab/RC run, further DDL needs schema 21 and a guarded
migration. Local pathname reuse remains allowed; no btime result is an NFS absence
or settlement witness. Source accounting, typed persisted validation, restart
acceptance and activation remain unchanged/open.

B worker evidence: core-lib 5/5; store-lib 243 passed, 6 ignored; actual-FD birth
capture control 1/1; qualification direct claim-child scenarios 2/2. Both-mode
workspace/all-test-target compile and Clippy, fmt/diff and both trace checks
passed. Full fs-lib attempt: 84 passed, 3 ignored and 3 prerequisite failures
(missing FILE_MOVER_TEST_EXECUTABLE for two migration controls and missing
regular-file mount fixture for ingress); this is NOT a full fs pass. Native
API/TLS/SLES, perf and NAS BTIME/fallback evidence remain coordinator work.


## Review correction: timestamp support is not immutability

Coordinator decision: do not trust NFS time_create; client/copy-tool-settable
creation timestamps cannot disambiguate a fenced inode. fstatfs and statx use the
same already-open descriptor, so the filesystem type is not guessed from a path,
mount spelling or caller assertion. No statx request is needed for non-allowlisted
filesystems. NFS stays on v1/dev-inode fallback unless a future lab-NAS proof that
clients cannot change time_create is separately accepted by the user.

The four scripts nfs_claim_death_recovery.py,
nfs_claim_remove_death_recovery.py, verify-nfs-claim-link-death-recovery.py and
verify-nfs-claim-remove-death-recovery.py require version 1 at their source-identity
checks (around line 51). The verification pair also requires eight fields. These
remain correct under the allowlist: NFS always encodes v1, regardless of its BTIME
mask. No script was relaxed or executed against a NAS/VM for this change.

Older unreleased schema-20 databases without the new birth_time DDL refuse open;
accepted here because there has been no persistent-state run or lab state to
preserve. The schema freeze/migration rule after that first run remains unchanged.

Trust-rework worker checks: filesystem trust/actual-descriptor controls 2/2 per
build; production/qualification workspace all-test-target compile and Clippy,
fmt/diff and both trace checks passed. The four NFS decoders were inspected,
not executed against a lab. No NAS immutability or operational proof is claimed.
