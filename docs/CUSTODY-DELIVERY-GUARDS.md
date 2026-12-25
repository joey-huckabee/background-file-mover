# R04-5a Slice 3: destination allocation and delivery guards

This follows the [native registry/admin guards](CUSTODY-ACTOR-GUARDS.md) and is
another bounded actor-coverage chunk, not quarantine activation. The foundation
still rejects nonempty persisted custody records before startup effects. No
command creates accepted quarantine records, and no existing state is converted.
Both Fenced and Resolved markers prohibit normal work until eligible history
clear; resolution is not permission to resume.

## Guarded owner operations

The following checks run on the serialized writer, before mutation, dispatch
permission or an ordinary replay. They use the shared `require_normal_effects`
reader; they do not substitute cancellation for the quarantine guard.

| Entry point | Refusal before effect |
| --- | --- |
| `delivery_candidates`, `is_delivery_candidate` | Exclude marked jobs by indexed marker lookup; ordinary unmarked jobs remain candidates. |
| `delivery_file_state` | Refuse the combined worker claim/transfer/directory snapshot used for ordinary delivery. |
| `transfer_capacity` | Refuse before granting an in-memory hold, including the no-limits early return. |
| Destination O1 prepare/resume | Refuse new permission and ordinary receipt reuse. |
| Destination O1 receipt and NoCreate retirement | Check the exact authoritative row and its marker before persisting evidence or retiring the row. |
| `validate_destination_directory` | Refuse ordinary use of a previously receipted directory. |
| P1 chain prepare and NoCreate retirement | Refuse the complete chain before inserting or removing members. |
| Transfer and manifest saves | Check inside the immediate transaction, before P1 resolution, receipt attachment or normal-fact updates. |
| P1 `resolve` | Check the job from the authoritative stored group before rewriting any member into an O1 receipt. |

Public saves already reject mismatched job IDs as InvalidContext. The writer
also checks a group's authoritative job before resolving its receipts,
independently of that public check. Refusal must not leave receipt rewrites
committed by the existing attach-refusal savepoint path. All chain members stay
as they were.
The guard adds no writer command, COMMIT, filesystem effect or dependency. No
startup, throughput or native performance result is inferred from that fact.

Read-only inspection of custody evidence remains available through its existing
interfaces. Blocking an ordinary delivery snapshot does not prohibit review of
original facts. This chunk does not implement the offline retirement/quarantine
commands, release admission accounting, delete/adopt objects or weaken normal
allocation authority, cancellation, capacity or corruption checks.

## Controls and their limits

Two store controls cover:

- Fenced/Resolved × Prepared/Receipted/Attached O1 destination rows, with
  directory and payload authority, all transfer phases and manifest phases 0–4.
- Fenced/Resolved × payload/manifest P1 groups: preparation, NoCreate and both
  chain-save and allocated-save routes refuse before changing any member.

Each control snapshots every retained table and asserts unchanged facts after
refusal. A panic checkpoint detects an unexpected dispatch/commit. An unrelated
unmarked ready job still appears in delivery discovery. Reopening opaque test
markers still returns UnsupportedSchema; these tests do **not** demonstrate
accepted records, operational post-restart quarantine or filesystem effects.

Two review nits are included: the producer `claim_gates` persisted-block stage
maps Quarantined to HTTP 409 `recording_blocked`, not retryable, while unrelated
storage errors retain 503; and the logging-off `/proc` observer skips ESRCH as
well as ENOENT for vanished task entries. Other errors and the parent-process
liveness assertion remain strict.

## Activation prerequisites and queued work

Remaining Slice 3 work includes complete typed persisted records and their
validation, startup continuation, cleanup/deletion dispatch and results,
accounting predicates, and cross-job claim-object/private-name fences plus
derived pre-quarantine NFS source-path holds. Diagnostic/result writers also
need actor review. Claim-side coverage is a separate chunk; this document does
not claim it landed merely because a response-mapping nit is included here.

**Before records can be stored:** exercise the real authenticated admin Retry
and Clear handlers with [A,Q,B], both marker states and restart. Require A/B
processing, Q counted skipped, Q unchanged, and single-job 409
`job_quarantined`. The existing layered store/response tests are not a substitute
for those handler tests. Do not lift foundation refusal until all required
actors and derived quotas/fences are covered.

After the Slice 3 PRs, the separate full-review fixes remain queued: a requested
stop counted as a delivery failure, and a temporary accept error killing the
daemon. Neither is fixed or attributed by these guards. The existing release
criterion requiring the qualification stop failure to be explained remains in
force; any recurrence stays stop-blocking until attributed.

No trace status, RC closure or FR release gate changes.

## Worker verification (2026-12-25, supplemental)

Production and nfs-qualification workspace/all-test-target compilation and
Clippy `-D warnings` passed with gate SQLite flags. Rustfmt, both trace checks
and the structural contract checker (123 fixtures, 19 operations) passed. The
pure claim-gate mapping and proc-task error-filter controls each passed 1/1 in
each emulated build. No new Rust line exceeds 100 columns.

Final x86-64 emulated store run: **221 passed**, six ignored, two process-self-
exec controls excluded. The first run had 220 passed and one new-test failure:
the cross-job public-save control incorrectly expected Quarantined rather than
the existing InvalidContext precheck. The corrected control checks both that
public refusal and the actual inner writer's authoritative-group refusal; the
clean full rerun passed. No production change was needed for that correction.

Native API/TLS, both SLES gate reports, performance measurements and independent
review remain coordinator work. Emulated unit tests do not qualify accepted
quarantine records, target filesystems or a release.

## Coordinator #173 merge report (2026-12-25)

#173 merged on main at `335cac0c` after main #172 was merged into its branch
(`90cd3f0`, preserving both R17 entries). Reviewer approved. Coordinator native
results: store 224, fs 84/87, TLS 40, production API 195/195; qualification API
195/196. The failure was `retry_admission_reads_the_clock_after_a_slow_allocation`
("retry did not reach Allocate", 20-second rendezvous deadline), then 3/3 passes
alone. See TEST-FLAKE-ANALYSIS.md; the failed full run is not counted as passed.
Startup showed no regression. Exact native test head/run IDs and timing numbers
were not supplied. Custody activation and release gates remain open.
