# R04-5a Slice 3: claim and claim-allocation actor guards

This chunk follows the native-fact/admin guards merged in #170. The separate
#171 follow-up handles multi-job admin skipping and the proc observation race.
This branch adds claim-side normal-effect gates, not accepted custody records.
The foundation still refuses every nonempty future audit/quarantine record at
startup. Full typed persisted validation and the complete actor/accounting/
source-fence set must land together before that refusal lifts.

## Guarded entry points

All checks use the shared Fenced/Resolved marker reader. Both states refuse
normal work with `StoreError::Quarantined`, independently of recording
cancellation. No new Store owner command or durability COMMIT is introduced;
checks run inside the existing serialized command/transaction.

| Path | Guard boundary |
| --- | --- |
| `get_for_effect`, `claim_start_state` | Refuse normal-work snapshots before the allocation gate/materialization. Ordinary get/status/claim/allocation inspection remain readable. |
| `begin_claim` / admitted variant | Check inside `begin_claim_in`, before normal intent insertion, existing-intent replay or the admission clock. |
| `finish_claim` | Check before confirmation or reservation release, including the final receipt. |
| `note_missing`, `claim_blocked`, `claim_admissible` | Check before deadline creation/expiry mutations; direct admission checks precede the clock callback. |
| Retry discovery | Exclude by marker inside the indexed candidate predicate, before typed loading. Never remove reservation facts to hide a quarantined job. |
| Claim allocation prepare | Check before authority/admission, clock, ID allocation or dispatch checkpoint. |
| Claim allocation receipt, combined receipt/attach, attach, Retiring and retirement completion | The shared exact-record helper checks the authoritative row's job before any transition/checkpoint. This includes NoCreate and RemovedAndSynced, so neither proof removes a quarantined row. |
| Recovered claim attachment | Every exact record is checked before promotion, normal intent insertion or recovery clock/checkpoint. |
| `finish_allocation_reconciliation` | Refuse removal of a quarantined job's review/problem marker. |

These are writer/metadata gates. The startup controller still needs to skip all
quarantined jobs before filesystem observations and non-claim continuation.
Read-only inspection is not an Apply permission. The exact-record decoder still
refuses corrupt/mismatched records; this does not weaken identity, epoch,
capacity, cancellation or durability checks.

## Controls and performance boundary

One matrix covers Fenced/Resolved × no allocation, Prepared, Receipted, Retiring
and Attached. The Attached cell completes the other file first, leaving an
existing final normal receipt whose completion would release the entire ledger.
The guard refuses it and preserves the reservation facts and active permits.
All claim/allocation transitions, missing/deadline mutations, reconciliation
completion and dispatch clocks/checkpoints refuse without changing any table.
An unrelated incomplete job remains discoverable; ordinary read-only inspection
remains available. Fake future records are injected only into an already-open
unit-test owner and still refuse on reopen; this is not operational restart or
accepted-format evidence.

The new discovery check is a job-primary-key marker lookup inside the existing
candidate query. Settled history still fails the canonical reservation probe
without typed reconstruction. No repeated startup sweep, file load, writer
round trip or extra fsync is added. Native sustained-load and benchmark
confirmation remain coordinator work; this is an ordering/complexity statement,
not a measured throughput claim.

## Still required before activation

Destination allocation/chain transitions, delivery/publication/manifest,
startup controller and other recovery paths, clock-anomaly/problem/diagnostic
writers, cleanup/deletion dispatch and results, quotas/accounting, narrow cross-job object/name fences, derived
pre-quarantine NFS source-path holds and full typed persisted records remain.
The guarded offline commands/proof providers remain separate later work.
No DDL/dependencies change; no NFS/deletion/deployment or release is enabled.
All trace, RC and FR status remains open at its existing evidence level.


## Worker verification (2026-12-24, supplemental)

Both production and nfs-qualification workspace/all-test compilation and
Clippy `-D warnings`, rustfmt and both trace checks passed with gate SQLite
flags. The focused ten-cell claim guard matrix passed. Final x86-64 emulated
store suite: **219 passed**, six ignored, two process-self-exec controls
excluded, including the four-command claim budget and retry discovery controls.
Native API/TLS/SLES, sustained-load and benchmark results remain coordinator
work. No operational quarantine/restart or release qualification is claimed.
