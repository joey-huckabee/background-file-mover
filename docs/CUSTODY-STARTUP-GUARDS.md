# R04-5a Slice 3: startup continuation and visible result refusals

This follows merged #184 (`9fcfead2`). Record activation remains **off**.
Nonempty custody records still refuse foundation validation; no quarantine or
retirement command is enabled. This chunk adds the startup actor prerequisite,
not accepted records or successful marker restart evidence.

## Startup selection before observation or continuation

`pending_allocation_jobs` keeps its finite allocation-ID cursor over at most
32 unresolved rows, using the existing three index ranges. In that same owner
turn it partitions the distinct returned job IDs by the shared marker reader.
Both Fenced and Resolved are excluded from continuation; an invalid marker state
is corruption. The page separately reports quarantined job IDs for diagnostics.

The recovery driver logs `quarantined_allocation_continuation_skipped` once per
job and does not call `reconcile_job` for it. Consequently it does not acquire
its destination scope, spawn an observation/create child, mark an allocation
fence, resolve a P1 group, record a receipt, attach recovered claims or retire a
Retiring+absent row. **Metadata-only Retiring+absent retirement is also skipped.**
All pending facts and dependency sets remain preserved. Raw O1/P1 inspection and
per-job pending readers remain inclusive; suppression never removes evidence.

The cursor's last/through/complete values use physical rows, before the partition.
An entirely quarantined page is not mistaken for the end of the journal:
ordinary jobs after it still reach recovery. P1 members may span physical pages;
quarantine excludes their whole job without decoding/decomposing them into O1
records or treating their private child names as permission. Normal recovery's
whole-job dependency/group rules remain unchanged.

This runs after full typed state validation and under continuous startup
InstanceGuard/worker exclusion, before normal workers. Offline quarantine cannot
race that selection. `reconcile_job` is private and reached only from the
non-quarantined page list under that exclusion. Global validation must still
validate **all** custody/journal records before effects when accepted formats
land; this selector is not a corruption-validation shortcut. SQL errors and
invalid records still fail startup closed. The startup error audit in
[CUSTODY-FAILURE-ROUTING.md](CUSTODY-FAILURE-ROUTING.md) names
`allocation_recovery.rs` and its receipt/attach/fence/retirement calls explicitly.

There is no new owner command or durable commit. There are at most 32 indexed
marker lookups per pending-row page, never a per-job traversal of retained
history. Empty-journal startup adds no marker lookup; the existing presence
fast path remains. The query-cost control retains 100,000 Attached rows, proves
bounded pending-row discovery, and confirms that the empty pending selector
needs no marker read. This is a code/query-cost observation, not a new READ_STARTUP
or sustained-load measurement.

## Visible result refusals

All eight `effect_failure::Write` variants emit
a distinct `quarantined_*_result_not_persisted` event code, with job ID and a
static stage code in the structured diagnostic. Distinct stage events prevent
one Info event from coalescing away a cleanup Warn for the same job. Retained deletion, destination cleanup and source cleanup
use **Warn**: a filesystem operation may already have happened even though its
result is refused. The other five use **Info**. The OFF/legacy path prints the
same event/stage/job without a raw request, path, payload or error string. No
log claims the filesystem effect was undone, and logs grant no custody authority.
The existing level/budget/coalescing policy applies; these are not durable audits.

Controls pin severity/stage/job for all eight variants and assert that only
Quarantined emits the refusal event. Success stays successful; genuine failures
still latch service failure. The existing lifecycle control still protects a
clean requested stop and sticky prior failure. The automatic-cleanup eligibility
arm indentation is corrected; the unreachable eligibility branches are otherwise
unchanged.

## Remaining before activation

Still required are derived counted-job and normal/pending admission-byte
predicates plus truthful quota/raw-inventory reporting; narrow cross-job claim
identity/private-name fences; and derived pre-quarantine NFS source-path holds
with active-permit precedence. None is supplied by startup suppression.

Complete typed persisted audit/member/marker validation must cover every fact,
O1/P1 dependency set, work-stop relationship and source release. Only after the
complete guard set and accepted formats are ready can the foundation refusal
be replaced. Successful marker restart, real authenticated handler-to-store
coverage after restart, and the no-observation/no-continuation filesystem matrix
remain required with those accepted records. Current tests inject opaque markers
only into an already-open test owner; they are selector/actor controls, not a
successful daemon startup with accepted markers.

Offline proof/command/crash controls and R04-5b's lab-NAS qualification remain
separate. No schema, dependency, public API vocabulary, trace status, RC or FR
gate changes. Stop attribution remains release-blocking.

## Coordinator #184 evidence (reported 2026-12-25)

Qualification API **200/200**, production API **199/199**, store **233/233 on
rerun**, filesystem **84/84**, qualification filesystem **87/87**, TLS **40/40**.
An earlier store-lib failure did not recur; its test name/run ID were not
supplied, so no cause is assigned and the rerun does not erase that observation.
These are #184 results, not native evidence for this follow-up.

## Worker verification (2026-12-25, supplemental)

Both production and nfs-qualification workspace/all-test-target compilation and
Clippy `-D warnings` passed with gate SQLite flags. The final emulated store run
passed **232**, with six ignored benchmarks and two self-exec controls excluded
(`abrupt_exit_recovers_committed_work_from_uncheckpointed_wal`,
`separate_process_reopens_committed_acceptance`), in 328.54 seconds. Excluded
controls are not counted as passed. The focused cursor/query-cost, O1 phase and
P1 group controls passed; the full store run includes them.

Result/lifecycle/logging controls passed **2/2 in each emulated build**. An
additional real stderr check observed 16 refusals across eight distinct event
codes in each build, with the expected job/stage fields. The control pins
Info/Warn selection and preserves genuine-error/sticky-failure behavior.
Rustfmt, diff, 199/199 trace mapping, trace-decision consistency and contract
fixtures passed; full OpenAPI conformance was not run. Native API/TLS, both SLES
gates and startup/sustained-load measurements for this chunk remain coordinator
work. Successful accepted-marker restart is not claimed.
