# R04-5a Slice 3: cleanup/deletion actor guards

This chunk follows #172/#173, merged on main at `471d9d9` and `335cac0c`.
It extends normal-effect guards to cleanup/deletion discovery, worker snapshots,
authorization and result persistence. It does not activate custody records.
Opaque markers still refuse on reopen; no operational quarantine command or
accepted persisted-record format is introduced.

## Boundaries

Fenced and Resolved both forbid normal work, including for committed jobs that
ordinary cancellation deliberately skips. Discovery omits marked jobs before
loading their normal facts; it must keep finding unmarked jobs. A stale work
snapshot is not permission to alter a marker's job.

| Entry point | Guard |
| --- | --- |
| `pin_destination` | Immediate transaction: refuse before creating or replaying the pinned destination fact, including the cleanup worker's open path. |
| Destination O1 prepare | Move the guard inside the existing immediate transaction, ahead of the cold-start fence refusal and row changes. |
| Destination O1 resume lookup | Read marker, cancellation, existing row and capacity in an immediate transaction; an absent row still goes through guarded preparation in its next owner turn. |
| `next_deletion_target`, `next_destination_deletion` | Exclude markers inside the existing pending-target queries. Active confirmed passes remain untouched. |
| Destination/source-cleanup session opening | Replace inspection `get` with existing `get_for_effect`, before child launch or destination filesystem observation. |
| `retained_deletion_claim` | Guard the source-deletion worker's claim snapshot before dispatch; the confirmed pass and filesystem custody checks remain independently required. Ordinary `claim_intent` inspection stays readable. |
| `next_automatic_cleanup`, `automatic_cleanup_eligible` | Exclude markers during superseded-attempt discovery and return false on the stale work recheck. |
| `next_source_cleanup`, `source_cleanup_eligible` | Exclude markers during discovery and before job materialization on the stale work recheck. |
| `authorize_source_cleanup` | Immediate transaction: refuse before recording or replaying authorized removal intent. |
| All four cleanup/deletion result methods | Immediate transaction: refuse before recording success, failure, warning, backoff, target/pass completion or custody release. |

The cleanup-session snapshots replace their existing job lookups, and the
source-deletion snapshot replaces its claim lookup; no writer round trip is
added. Automatic cleanup result insertion now uses an explicit immediate
transaction instead of its previous single-statement autocommit: one
write commit remains. Resume's read transaction commits no row changes. These
are ordering statements, not measured latency or throughput results.

No discovery or refusal erases reservation, claim, allocation, transfer,
cleanup, target or pass facts. Counts and retained-source release evidence stay
as they were. No automatic delete/adopt, NFS absence inference, admission-quota
release or normal-effect custody relaxation is added.

## Controls

Four store tests cover:

- Fenced/Resolved × unpinned/pinned destination binding: both new pin and replay
  refuse; prior observation remains readable and unchanged.
- Fenced/Resolved × no cleanup row/Intent/Failed/Removed move cleanup: stale
  eligibility returns false; authorization and all outcome types refuse,
  including an empty result batch; backoff and authorization facts remain.
- Fenced/Resolved × manual retained-source/unfinished-destination passes:
  discovery skips Q, source worker snapshot refuses Q, result writers cannot
  finish targets or passes. A higher-ID ordinary job is still discovered.
- Fenced/Resolved superseded-attempt cleanup: discovery/recheck skip Q and
  stale success/failure reports cannot write deletion results.

The controls use ordinary valid setup paths before injecting an opaque marker
into an already-open owner, then compare every retained table across the
refusals. Positive discovery/eligibility checks precede the marker. Read-only
custody/status inspection remains available. They do not claim accepted-record
restart support, remote settlement or actual filesystem deletion evidence.
Existing #173 O1/P1 controls also exercise prepare/resume after their transaction
placement changes.

## Still required before activation

Startup continuation must skip marked jobs before filesystem observation and
metadata-only reconciliation. Diagnostic/problem/clock-anomaly writers and
cancellation settlement still need actor coverage. Derived accounting predicates,
cross-job object/private-name fences and pre-quarantine NFS pathname holds,
complete typed persisted records, offline command/proof/crash controls and the
real authenticated admin Retry/Clear handler matrices remain outstanding.

The Retry/Clear matrices must exercise [A,Q,B], both marker states and restart,
with Q counted skipped, A/B processed, unchanged Q and strict single-job 409
`job_quarantined`. Layered store tests do not replace those handler tests.
Foundation refusal stays in place until all activation prerequisites are met.

After Slice 3, the requested-stop-counted-as-delivery-failure and temporary
accept-error daemon-exit findings remain separate fix PRs. The release rule
requiring the stop failure to be attributed remains unchanged. No trace status,
RC closure or FR gate changes.

## Worker verification (2026-12-25, supplemental)

Production and nfs-qualification workspace/all-test-target compilation and
Clippy `-D warnings` passed with gate SQLite flags. Rustfmt and both trace
checks passed; no added Rust line exceeds 100 columns. Final x86-64 emulated
store suite: **226 passed**, six ignored, two process-self-exec controls
excluded. All four new guard controls and existing O1/P1 and writer-budget
controls passed. This includes merged #172/#173 and the final guarded worker
snapshot changes.

Native API/TLS, both SLES gate reports, performance measurements and independent
review remain coordinator work. These checks qualify neither accepted custody
records nor remote deletion, NFS settlement or a release.

## Coordinator #174 merge report (2026-12-25)

#174 merged at `9cb10751`; reviewer approved. Coordinator native results:
store 228, fs 84/87, TLS 40, qualification API 196/196 and production API 195/195.
Same-host startup: main 16.05/16.58 seconds; #174 16.16/17.32 seconds. Means are
16.315 vs 16.740 seconds, about +2.6%. The coordinator considers this within
noise but trending upward; the cause is not attributed. Exact native run IDs
were not supplied. Do not add per-history-job quarantine probes to startup.
This observation does not close performance or release qualification.
