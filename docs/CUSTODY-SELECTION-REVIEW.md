# R04-5a.2a: typed allocation selection and request identity

This slice starts from merged #164 (`d0709024`). It implements the read-only
selection/identity portion of the next
[build-order step](QUARANTINE-SCHEMA-FOUNDATION.md#remaining-build-order), under the
approved [retirement](ALLOCATION-RETIREMENT-DESIGN.md) and
[quarantine/NFS](ALLOCATION-QUARANTINE-NFS-DESIGN.md) designs. It adds no command,
listener, filesystem observation, audit/quarantine mutation or final review token.
The existing refusal of nonempty future custody tables stays in force. R04-5a/b,
R04-6 and every FR gate remain open.

## Shipped library surface

`custody_review::AllocationSelection` validates 1–64 distinct positive first IDs.
The selection is a set: it sorts IDs canonically but never silently deduplicates.
`StateInspection::inspect_allocation_selection` uses one read-only SQLite
transaction. Missing IDs return a bounded `Missing` result before loading units;
there is no partial success, success inference or tombstone reconstruction.
A future apply command must first perform its guarded UUID audit lookup, before
opening full StateInspection or calling this new-operation reader. Only after an
audit miss may it map missing units to `no_longer_tracked_outcome_unknown`.

Existing O1/P1 decoding, linkage and scope validation are reused. Internal P1
slots, overlapping selections, Attached rows and mixed jobs refuse. A P1 group
counts as one selected unit and all of its physical members; the aggregate cap
is 1024. Only summaries are accumulated (first/last ID, member count, O1 kind or
P1 encoding, phase and receipt presence); a complete group is decoded at a time.
The response also exposes the recorded cancellation and Committed state. Those
are observations, **not an eligibility verdict or absence claim**.

The current version-2 `metadata_digest` binds schema, state instance, canonical selection,
all stored facts for that job (including retained/unselected allocation units),
and shared source enrollment/ownership. Rows stream in stable key order through
length/type-framed SHA-256; original bytes are preserved, never normalized or
returned in the digest. Job predicates use existing indexes. Memory does not grow
with the number of normal rows. Cost is linear in the selected job's stored
facts, not all retained jobs; the caller's existing full StateInspection validation
still has its ordinary startup cost. No new reader runs on daemon startup,
producer admission or retry-discovery paths.

This digest intentionally is **not the final confirmation review digest**. Current
configuration/authority, normal-effect eligibility, dependency closure and later
observation proofs must still be bound by subsequent reviewed layers. No caller
may use this intermediate digest as apply authority.

`RetirementCommand` contains only immutable apply inputs: canonical request UUID,
state instance, canonical first-ID set and supplied confirmation-review digest.
Its bounded `CR1;` length-prefixed codec also binds the literal `retire` action;
unknown versions/actions, noncanonical framing/numbers/UUIDs, extra fields,
duplicates and oversize records refuse. Its request digest has a separate
`custody-retirement-request-v1` domain. Computing/decoding it needs no database,
old units, current eligibility or new preview. Thus a later audit-first replay
can compare stored request/review digests even after the old rows were retired.
These are library types; no stored future audit format is enabled by this slice.

## Remaining reviewer nit from #164

An older `allocation …` problem is now kept only when its canonical named ID is
still pending **for that job**. The upsert uses a primary-key lookup, not a scan
of history. A resolved/absent ID, Attached allocation, foreign job or malformed
marker is replaced even if its timestamp is recent: allocation markers cannot
fall through to the separate ordinary-error recency rule. A still-pending fence
or an associated ordinary native error remains preserved. Diagnostics still
supply no custody authority.

Controls include retirement of an older claim allocation followed by a new
allocation on the same job, plus Attached, absent and foreign-job names. The API
fence fixture checks its surviving pending units, not merely an `allocation `
prefix. Stop/delivery-failure and temporary accept-error findings are reserved for
the coordinator's separate fix PRs; their product paths are untouched here.

## Build order after this slice

1. This typed selection/snapshot and immutable request identity layer.
2. Typed normal-effect/audit member registry and shared eligibility predicates;
   counted-job/pending-row predicates, committed cleanup prohibitions, narrow
   claim-object fences and derived pre-quarantine NFS source-path holds.
3. Complete actor guards and typed persisted audit/quarantine validation together.
   Keep future-record refusal until all actors enforce the marker consistently.
4. Guarded UUID-first command/replay, cancellation-first preview, supervised local
   absence proof, retirement/quarantine transactions and their crash/refusal cells.
5. R04-5a exact-artifact evidence. R04-5b NAS proof and R04-6 remain separate.

No synthetic audit/quarantine record becomes active merely because CR1 decodes.

## Validation commands

From `rust/`, with the usual gate SQLite flags, the coordinator can run:

```sh
cargo test -p mover-store --lib custody_review
cargo test -p mover-store --lib allocation_fencing
cargo test -p mover-store --lib
cargo test -p file-mover --test api
cargo test -p file-mover --features nfs-qualification --test api
```

Both SLES modes and independent review remain required. Tests cover bounded and
canonical selection/identity, immutable-field changes, SQL-only O1 inspection,
missing/Attached/mixed-job refusals, P1 indivisibility, unchanged database bytes,
job-fact versus unrelated-job changes, corrupt-last-row refusal and the resolved
fence regression. Worker compile/runtime results are recorded after verification;
they do not replace native exact-artifact qualification.

Worker verification (2026-12-20, supplemental): both production and
nfs-qualification workspace/all-test-target compile checks and Clippy
`-D warnings` passed with the gate SQLite flags; rustfmt and both trace checks
passed. Focused selection/identity tests passed **6/6**, diagnostic tests **3/3**.
The x86-64 emulated full store suite passed **204 executable tests**, six ignored,
with two process-self-exec controls excluded because this emulator cannot execute
their child invocations. Native API/SLES and exact-artifact evidence remain
coordinator work; no native qualification/performance result is claimed here.


## Slice 3 prerequisite: complete custody digest coverage

#165 is merged on main at `e4a42279`; the coordinator reported reviewer approval,
native-suite success and green CI. Before Slice 3 accepts persisted custody
records, this separate prerequisite adds `custody_resolution_audit`,
`job_quarantines`, `quarantine_work_cancellations`, `quarantine_claim_fences` and
`source_path_releases` to the same job-filtered digest registry. Audit member
rows are also included by joining through their owning audit's job ID, rather
than treating them as global or omitting them because they lack `job_id`.

A schema-inventory regression reads table/column metadata (including generated
and differently cased column names) and requires every table with `job_id` to be
in the actual hashing registry or an explicitly reasoned exclusion. There are
currently no exclusions. It rejects stale/duplicate registry entries and proves
that a planted future job table is detected. Mutation controls cover all five
tables plus members: same-job changes stale the digest; other-job changes do not.
The opaque synthetic fixtures remain refused by Store and StateInspection; they
are not accepted quarantine or NFS witness records.

The source-path release table gains a job-leading index matching the new filtered
ordering, with a query-plan control. This extends unreleased schema-20 DDL: older
disposable schema-20 fixtures must be recreated and mismatched DDL refuses rather
than silently migrating. Normal 19→20 migration creates the empty index under
the existing verified-backup contract. No stored custody fact changes.

Because framed coverage changes, the intermediate digest domain advances to
`custody-allocation-metadata-v2`. The immutable CR1 command codec/request digest
is unchanged. Old intermediate metadata hashes were never final apply tokens;
fresh future review must use the current format. No actor/table activation,
quarantine mutation, proof provider or command is enabled here. This prerequisite
must land before Slice 3 activates those tables; its typed-record and complete
actor-guard implementation remains subsequent work.


Prerequisite worker verification (2026-12-20, supplemental): production and
nfs-qualification workspace/all-test-target compilation and Clippy `-D warnings`
passed with the gate SQLite flags. Rustfmt and both trace checks passed. The
focused review tests passed **9/9**; the x86-64 emulated store suite passed
**207 executable tests**, six ignored, with two process-self-exec controls
excluded because this emulator cannot execute their child invocations. Native
API/SLES qualification remains coordinator work; these are not native gate results.


### Schema-20 DDL freeze

Schema-20 DDL may be amended only before the first run that retains state between
runs: R04-5b lab-NAS qualification, R04-6 target evidence, or any release candidate.
All Slice 3 DDL amendments must land before any such persistent lab state exists.
After that boundary, every DDL change requires schema 21 and a guarded migration;
recreating disposable fixtures is no longer an upgrade strategy. A regression
creates a fresh schema-20 database, drops `source_release_jobs`, and requires both
Store and StateInspection to return `UnsupportedSchema` without changing database
file bytes, checked separately after each refusal.

The old-layout control exposed that direct `Store::open` previously relied on
external compatibility/inspection checks for exact DDL. It now invokes the same
schema validator before writable settings and typed-state reads, so direct opens
also refuse the missing index. This is a startup refusal strengthening, not just
a test/documentation change; native startup and suite verification should include
this follow-up head.

Follow-up worker verification (2026-12-20, supplemental): both workspace/all-test
compile modes and Clippy `-D warnings` passed, with rustfmt and both trace checks.
The final x86-64 emulated store run passed **208 executable tests**, six ignored,
two process-self-exec controls excluded. Two rollback fixtures now install their
fault triggers after supported-DDL validation and remove them before reopening;
the rollback and retained-fact assertions remain. Native qualification is pending
on this follow-up head.


## Slice 3 opening-refusal prerequisite

#166 merged on main at `48acb882`. Slice 3 starts with the two reviewed open-path
corrections, kept as a small prerequisite before the typed normal-effect and
complete actor-guard changes. `check_compatibility` relies on the exact DDL check
inside `Database::open` rather than repeating it.

A regression reproduced a refused writable open returning `UnsupportedSchema`
while its connection close checkpointed committed WAL frames, changing the main
database bytes. The connection now enables `SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE`
before its first database read. Every early return leaves it enabled; only an
entirely successful open restores normal close-checkpoint behavior. This is a
connection setting, not a persistent database or DDL change, and uses the existing
rusqlite/SQLite API. No extra full validation or job sweep is added.

The new control closes the last writer with committed, uncheckpointed schema
changes, verifies the main database is unchanged and WAL frames exist, and then
checks refusal and exact main/WAL bytes after StateInspection, compatibility,
history-maintenance and writable Store opens. No other live writer can hide a
close checkpoint. A positive control verifies a successful open reads committed
WAL data, restores close checkpoints and checkpoints on close. Shared-memory
lock/index sidecars are volatile coordination state and are not claimed byte
identical. Existing no-WAL refusal and schema-freeze controls remain.

This prerequisite activates no custody records, actor bypass, CLI or proof
provider. The documented typed registry, quota/fence predicates and complete
actor guards still precede any table activation. All release gates remain open.

Worker verification (2026-12-20, supplemental): both production and
nfs-qualification workspace/all-test-target compile and Clippy `-D warnings`
checks passed with gate SQLite flags; rustfmt and both trace checks passed.
The x86-64 emulated store suite passed **210 executable tests**, six ignored,
two process-self-exec controls excluded, including all **12 custody review
controls**. The pending-WAL control failed on the pre-fix implementation at the
post-refusal main-file byte comparison; it passes after suppressing close
checkpoints. Native API/SLES and performance confirmation remain coordinator
work; no native qualification result is claimed.


### Migration connection follow-up

#168 is merged on main at `91d1f973`; reviewer approval and green native/CI
results were reported by the coordinator. The next small Slice 3 prerequisite
extends the close-checkpoint protection to `migrate_legacy` and the shared
`additive_upgrade` path. Each writable connection sets
`SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE` before its first database read, keeps it on
refusal/rollback, and clears it immediately after `tx.commit()` succeeds, before
`after_commit`. A reported post-COMMIT error remains a committed migration,
never permission to restore an old snapshot. Existing checkpoints are unchanged.

Controls exercise legacy 11→12 and additive 19→20 with a committed metadata frame
left in WAL and no live reader on the target. An independently verified inspection
copy avoids a target reader accidentally masking a close checkpoint. They cover
changed-target DDL refusal, injected cuts at `before_create` and `before_commit`,
success and an injected `after_commit` error: six pre-COMMIT cells preserve exact
main/WAL bytes; four committed cells preserve the new version and metadata and
restore normal close checkpointing. The pre-fix legacy changed-target control
failed its main-file comparison, confirming the test detects the reported bug.

This prevents a connection close from checkpointing prior committed frames; it
is not a promise that a large attempted migration can never spill uncommitted
frames to WAL. These small rollback fixtures fit in cache. No backup, exclusion,
comparison, refusal, migration-stage or actor/table-activation rule is weakened.
Typed registry/guard work remains subsequent, with all release gates open.

Worker verification (2026-12-20, supplemental): production and nfs-qualification
workspace/all-test-target compilation and Clippy `-D warnings` passed with gate
SQLite flags; rustfmt and both trace checks passed. The focused migration-WAL
tests passed **2/2**, covering ten cells. Final x86-64 emulated store results:
**212 passed**, six ignored, two process-self-exec controls excluded. Native
API/SLES qualification remains coordinator work; these results do not close a
trace status, RC item or release gate.
