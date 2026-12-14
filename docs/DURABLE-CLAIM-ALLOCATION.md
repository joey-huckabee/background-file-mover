# R04-2: durable claim allocation

**Successor:** [R04-4 allocation recovery](DURABLE-ALLOCATION-RECOVERY.md) authors
per-job fencing/reconciliation and guarded inspection. Pending validation/review;
on its validated merge it supersedes this increment's temporary whole-daemon
pending-journal refusal. The historical cells/results below remain predecessor
evidence, not execution of the new recovery path.

Implements the claim-private class from the user-approved
[allocation design](DURABLE-ALLOCATION-DESIGN.md), following
[schema foundation R04-1](DURABLE-ALLOCATION-SCHEMA.md). No schema change, new
crate, public producer contract, TLS budget or protocol deadline change.
Recording/layout, payload and manifest staging remain R04-3. RC-06 and all FR
gates remain open; this is not the four-class final-artifact evidence ledger.

## Order and authority

The executable's claim parent now performs:

1. Observe through the existing supervised child and validate the reply/modes.
2. Prepare the typed allocation in an immediate writer transaction. Check immutable
   job/file membership, source binding/pin, instance, cancellation, capacity and
   (timer retry) fresh admission. Commit and consume the allocation ID before
   dispatching exclusive create. Check the bounded internal capsule before prepare.
3. The child checks the inherited instance/worker epoch, original-state enrollment,
   binding/pin and exact descriptor. Re-observe root/parent/namespace modes and
   source identity; exclusively mkdir, sync area/namespace/root, capture actual
   identity/mode, and return a digest-bound positive receipt. Parent waits through
   the child's actual exit, checks the claim/receipt and commits Receipted.
4. Recheck admission inside the writer; atomically mark Attached and install the
   normal `claims` intent. The source effect cannot run before this transaction
   succeeds. A rollback restores Receipted and leaves no normal claim permission.
5. Apply/reconcile the normal claim in a supervised child, then persist its existing
   completion receipt. Original claim identity and manifest/v2 encodings are unchanged.

[Writer transitions](../rust/crates/mover-store/src/allocations/claims.rs) own all
SQLite mutation. The [parent/child capsule](../rust/crates/file-mover/src/claim_worker/allocation.rs)
uses the existing authenticated inherited channel and worker exclusion. Worker
identity is the current recorded boot/namespace/process-group/start/guard epoch,
not just the coordinator PID. Instance ID comes from the validated original-state
enrollment and is checked against writer metadata; no extra instance-ID command
is queued per file. Capsule strings use R04-1's canonical codecs.

The source snapshot is checked again before mkdir. An authenticated negative
receipt with an explicit **no create attempted** flag, after actual child exit,
permits retiring Prepared metadata while retaining the consumed ID. The worker
clears this flag before invoking mkdir, including errors/unknown syscall outcomes.
This preserves pre-create source/parent/mode refusal and stable retry behavior.
It deletes no filesystem object. This narrow proof cannot be used for timeout, EIO, EEXIST, malformed reply,
lost child response or other uncertain outcomes. Those retain Prepared and fence.
It is not the operator acknowledgement command (R04-5).

If cancellation/deadline/capacity refuses attachment after a positive receipt,
commit **Retiring before rmdir**. Revalidate source authorization, root/source-parent/
namespace identities and modes, and the exact private inode/mode; use only plain
identity-checked rmdir of that empty directory. Sync namespace before acknowledging
completion; then retire the row with an explicit RemovedAndSynced proof. Changed,
nonempty or uncertain objects stay preserved and fenced. No recursive cleanup,
adoption, name-only ownership inference or source removal is introduced.

The daemon's initial producer and timer routes share this ordering. Old low-level
unbound mover-fs convenience APIs remain primitives for existing library fixtures;
they are not the executable's new guarded claim coordinator. The protected
`--transfer-one` path consumes already-recorded claims and allocates no new claim.

## Cancellation, capacity, clear and restart

Prepared/Receipted/Retiring reserve measured source bytes until attachment or
proven retirement. Attachment replaces that provisional reservation atomically
with normal claim accounting, without counting the same bytes twice. Unknown
allocations prevent cancellation settlement and history clear. History clears
Attached evidence with all normal linkage in its existing transaction; sequence
high-water survives. Normal `begin_claim` cannot bypass a pending allocation.

Discovery includes unresolved journals but grants no create permission. A re-ask
with an uncertain allocation and no normal intent refuses before another Observe/
Allocate in the claim path. Old committed claims still bypass producer paths.

**Intermediate-stage limit:** Attached claims pass normal startup validation and
recovery, including legitimate later claim-folder removal. Pending journals still
refuse before READY with `AllocationRecoveryRequired`. This includes a crash/stop
between preparation and attachment or retirement. Even a Prepared name that looks
absent or a Retiring name that looks absent is not automatically reconciled here:
protected startup reconciliation/inspection is R04-4; operator-acknowledged
retirement is R04-5. Preserve state and all objects; do not remove locks, journal
rows or unknown content to bypass refusal. No real-host operation is authorized.

## Authored controls and evidence limits

[Store tests](../rust/crates/mover-store/src/tests/claim_allocations.rs) exercise
preparation/existing-row redispatch refusal, scope/capacity/cancellation/deadline refusal,
receipt rollback, atomic attachment rollback, capacity conversion, Retiring and
retirement rollback, wrong proof/phase, cancellation deferral, clear rollback and
consumed IDs. Fault triggers run on the existing writer, not a second connection.

[API controls](../rust/crates/file-mover/tests/support/claim_allocations.rs) drive
actual coordinator/claim children. Kill only the owned coordinator, release the
synthetic pause and reacquire the real instance guard before offline read-only
inspection. No second Store writer is opened alongside a daemon. Authored cells:

| Cut | Durable state / object | R04-2 restart assertion |
| --- | --- | --- |
| Before prepare | No journal; no area | Ordinary startup/re-ask succeeds; original preserved until claim. |
| Prepare transaction before COMMIT (after journal/sequence writes) | Rollback: no journal/area | Ordinary startup/re-ask succeeds; no source effect. |
| Prepare COMMIT returned, acknowledgement withheld | Prepared; no area | Refuse before READY; committed ID remains consumed. |
| Prepared commit acknowledged, before child | Prepared; no area | Refuse before READY; preserve original. |
| mkdir returned, before sync | Prepared; area present | Refuse; do not adopt or remove it. |
| All allocation syncs returned, before child reply | Prepared; area present | Refuse; durable ownership receipt is missing. |
| Child exited/reply parsed, before receipt persistence | Prepared; area present | Refuse; in-memory reply was lost. |
| Receipt transaction before COMMIT | Rollback: Prepared; area present | Refuse; never infer durable receipt from an uncommitted update. |
| Receipt COMMIT returned, acknowledgement withheld | Receipted; area present | Refuse pending R04-4; preserve original. |
| Attach transaction before COMMIT | Rollback: Receipted; no normal claim | Refuse; no source-effect permission. |
| Attach COMMIT returned, acknowledgement withheld | Attached + normal unfinished claim | Normal recovery/re-ask 202; no guessed rollback. |
| Receipted commit acknowledged | Receipted; area present | Refuse pending R04-4; preserve original. |
| Attached commit acknowledged, before source effect | Attached + normal unfinished claim | Normal recovery/re-ask 202; reused producer path remains untouched. |
| Retiring transaction before COMMIT | Rollback: Receipted; area present | Refuse; rmdir was never dispatched. |
| Retiring COMMIT returned, acknowledgement withheld | Retiring; area present | Refuse pending R04-4; retain receipt. |
| Retiring commit acknowledged, before release | Retiring; empty area present | Refuse pending R04-4; no Receipted/absent ambiguity. |
| rmdir returned, before namespace sync | Retiring; area absent | Refuse pending R04-4; preserve original. |
| Release child exited, before row retirement | Retiring; area absent | Refuse pending R04-4; retain evidence. |
| Retirement transaction before COMMIT | Rollback: Retiring; area absent | Refuse pending R04-4; retain receipt/high-water. |
| Retirement COMMIT returned, acknowledgement withheld | Row gone; ID consumed | Normal startup; deadline block still preserves original. |
| Retirement commit acknowledged | Row gone; ID consumed; deadline block retained | Normal startup; original stays unclaimed. |
| Injected allocation sync EIO after mkdir | Prepared; empty area present | Refuse; no positive receipt/attachment/source effect. |
| Existing foreign area, including unknown content | Prepared after exclusive-create refusal | Never adopt/delete; repeated asks and restart preserve content/original. |

The twenty-one pause/death cuts and sync-EIO outcome are qualification-only; the
production build compiles out pauses and ignores the injected sync/clock faults.
The sync-fault control also checks this production behavior. Foreign-content
refusal runs in both modes. The attach-expiry fault samples i64::MAX **only** in
the qualification attachment clock, after real preparation; it never changes a
production deadline or the existing retry budget.

These are authored tests, **not executed evidence**. Checkpoints around the five
writer COMMIT boundaries exercise real coordinator death before commit and after
commit with acknowledgement withheld, as well as the forced rollback controls.
Production supplies an empty checkpoint function: no filesystem work, failure or
blocking is added to its writer. Qualification callbacks touch only the private
local rendezvous. This does not simulate power loss or kill *inside* SQLite's
commit syscall. R04-6 retains the full exact-artifact/fault/evidence ledger;
R04-3…5 remain separate work. No NFS negative-
lookup, power-loss, inode-reuse or cross-host fencing guarantee is inferred.

## Validation and performance to run

Worker checks: 226/226 portable Python tests, both trace checks (199/199 mapped),
contract-candidate checks and whitespace checks passed. Python SQLite confirmed
that the pending-capacity query uses `allocation_pending` phase-index SEARCH;
that smoke check is not Rust/runtime qualification.

Worker has no Cargo. Coordinator fmt/clippy, Rust execution, both SLES modes and
independent review remain pending for this change. Run the existing gate SQLite
flags, matching actual executable/profile and normal namespace workflow:

```sh
cargo fmt --manifest-path rust/Cargo.toml --check
cargo clippy --manifest-path rust/Cargo.toml --workspace --all-targets -- -D warnings
cargo test --manifest-path rust/Cargo.toml -p mover-store --lib claim_allocation -- --nocapture
FILE_MOVER_TEST_EXECUTABLE="$PWD/rust/target/debug/file-mover" cargo test --manifest-path rust/Cargo.toml -p file-mover --test api claim_allocations -- --nocapture
```

Run the API command with the qualification test/binary build as well; production
pause-case early returns are not crash qualification. Then full mover-store/lib,
API/TLS suites and both SLES gates. Include the existing same-host READ_STARTUP,
retry-discovery 10K×256 benchmark and sustained sender test (five logging-off runs):

```sh
cargo test --manifest-path rust/Cargo.toml -p mover-store --release --lib read_startup_at_ten_thousand_jobs_does_not_repeat_content_validation -- --ignored --nocapture --test-threads=1
cargo test --manifest-path rust/Cargo.toml -p mover-store --release --lib retry_discovery_ten_thousand_settled_jobs_benchmark -- --ignored --nocapture --test-threads=1
cargo test --manifest-path rust/Cargo.toml -p file-mover --test api sustained_sender_load::timer_retries_do_not_starve_under_sustained_sender_load -- --nocapture --test-threads=1
```

Prepare/receipt/attach introduce three durable transactions instead of the old
single begin-claim transaction, so live transfer overhead must be measured, not
inferred from startup. Indexed SQL scope validation avoids extra full job loads;
pending capacity scans use phase IN (0,1,3), permitting the phase index to skip
settled Attached history. Child-operation budgets, producer FIFO/replay credit,
pass-end discovery and API deadlines are unchanged. No batching that starves
writer commands and no timeout/assertion relaxation is used to hide new costs.

The old 10K×256 fixture contains historical claims with an empty allocation journal;
it remains the comparable #140/#142 control, not a measurement of millions of
new Attached journal records. Full retained-journal scale evidence is still owed
alongside the later class/final-artifact work. Record all results and limitations
before claiming this package or RC-06 complete.

## Coordinator results and direct-child fixture correction (2026-12-14)

At `1aa396c`, WSL namespace validation reported fmt/clippy clean, mover-store
146/146 and mover-fs 81/81. The full API suite was **166/168**, with two
reproducible direct-claim-child failures. These are failed predecessor evidence,
not a passing package result.

Both direct-child tests still sent the retired Allocate fields (`claim` and
`directory_modes`), instead of the durable allocation capsule. They also held an
unbound source lock without the enrolled-source and worker-epoch authority now
required by Allocate. The correction updates the fixtures, without relaxing the
product decoder: retain the instance guard/epoch, bind and authorize the source,
commit Prepared before dispatch, validate/persist the allocation receipt, and
attach before Apply. The existing lost-Apply-reply/reconciliation and producer
path-reuse assertions remain. The changed-observation case now also checks the
exited child's explicit no-create proof and journal-only retirement. The shared
reply helper captures bounded stderr/channel diagnostics on failure, redacting
arbitrary values and protocol JSON; a pure test guards diagnostic redaction.
Coordinator execution of these corrected tests is pending.

Same-host release measurements at `1aa396c`: READ_STARTUP writer validation
17.51 s versus main 16.73 s (about +4.7%; #157 measured 16.96 s). Debug writer
validation was 60.87 s. Retry discovery was 570 ms, queued scope 1.81 ms and
accept 74 ms. These startup/discovery measurements do not establish live-claim
throughput after the additional durable transactions; sustained-load evidence
remains required. This correction changes tests and documentation only.


## Review corrections and interim release restriction (2026-12-14)

Coordinator validation at `a9b27f8` (fmt on `f9be7e31`) passed full API 169/169,
the two direct-child controls 2/2, and fmt/clippy. This predates the corrections
below; their Rust execution is pending.

- Journaled Release now requires an identity-checked successful rmdir followed
  by namespace fsync. NOENT is uncertain: a rename or a remote negative lookup
  is not a removal receipt. Retiring remains durable, including when a previous
  removal succeeded but its acknowledgement was lost. The legacy unjournaled
  release helper retains its old absence behavior; it cannot retire journal rows.
  New direct-child checks assert the exact Retiring row survives rename/removal;
  qualification daemon checks pause after the Retiring commit, change the area,
  complete the failed Release, and require startup refusal. Renamed objects and
  original source bytes are preserved.
- Non-retry cancellation at attach returns Cancelled. The parent retains that
  error, or AdmissionFull, through successful identity-checked retirement rather
  than replacing it with generic recording_blocked. Retry admission refusals may
  still return the scheduler's refused result. If Release itself is uncertain,
  retirement does not finish and the original admission error does not override
  that uncertainty. Store controls and qualification API assertions cover
  recording_cancelled (409) and retention_capacity (503). The post-receipt fault
  selector uses real serialized writer cancellation/limit changes; production
  ignores it.
- Prepare refuses every pre-existing allocation row with
  AllocationRecoveryRequired, including matching Prepared, Receipted, Attached
  and Retiring descriptors. Matching metadata is never mkdir redispatch authority.

**Until R04-4 reconciliation lands, any uncertain allocation causes daemon
startup to refuse with AllocationRecoveryRequired.** This conservative interim
behavior is acceptable only on unreleased main. No release or deployment may be
cut from main between R04-2 and R04-4; the standing separate release/deployment
authorization requirement also remains in force. R04-4 is not delivered here,
and RC-06 and all FR gates remain open.


## Current coordinator validation (2026-12-14)

At reviewer-approved `0c22b3d7`, WSL validation passed fmt/clippy, mover-store
148/148, mover-fs 81/81 and full API 172/172. These results cover the review
corrections above. The timer-cancellation follow-up below still needs execution.

Release READ_STARTUP writer validation was **17.65 s**, versus same-host main
16.73 s (about +5.5%) and #157's 16.96 s. Retry discovery was **640 ms**, queued
scope **1.94 ms**, and accept **123 ms**. Discovery increased from the earlier
547–570 ms observations; the cause is **not attributed**. These measured latencies
remain within the applicable 2 s / 10 s budgets; this is not evidence that there
is no performance regression or that live claim throughput has been measured.

The timer wrapper now normalizes a racing Store Cancelled result to Ok(None)
before problem recording and before returning to the retry loop's warning arm.
Producer claims still return recording_cancelled. Capacity, allocation recovery
and uncertain effects remain errors. A unit regression checks the silent
cancellation result and the retained error cases; the prior API checks continue
to protect producer error codes and uncertain Release fencing. No custody,
allocation-retirement, protocol deadline or shutdown exclusion is changed.


R04-2 is merged as #158 (`8fe7435a`). The next candidate is
[R04-3 destination allocation](DURABLE-DELIVERY-ALLOCATION.md); its authored
controls and performance obligations do not inherit the results above.


### Successor: combined successful receipt/attachment (2026-12-15)

The R04-3 [writer-turn correction](DURABLE-DELIVERY-ALLOCATION.md#writer-turn-reduction-after-ae09e357-2026-12-15-execution-pending)
authors a combined successful receipt + normal-intent commit. Apply still waits
for durable receipt/attachment. Its before-commit crash rolls back to Prepared;
after-commit/parent-receipted cuts now have Attached + unfinished claim, rather
than the historical separate Receipted stage above. Refusal still commits
Receipted before the original Retiring/removal protocol. Existing separate Store
transition APIs remain. The new controls require execution/review; prior evidence
above is not silently reclassified as proof of the fused implementation.
