# R04-5a Slice 3: restart refusal and diagnostic actor guards

This follows the merged stop fixes (#178–#181, main `f7ca1509`). Record
activation stays **off**. These controls do not complete Slice 3, resolve the
unattributed stop failure or close any release gate.

## Persisted-marker restart boundary

Foundation validation still refuses every nonempty custody audit/quarantine
record set with `UnsupportedSchema`. The new restart control persists opaque
Fenced/Resolved test markers for unfinished and committed jobs, closes the
writer, and attempts Store and StateInspection reopen twice. Every refusal must
preserve database bytes and all retained table rows, including the original
problem and custody facts. The markers are injected only into an already-open
test owner; there is no runtime command, bypass or accepted record format.

This is **restart-refusal coverage**, not successful post-restart quarantine
operation. Successful marker restart, authenticated handler-to-store tests after
restart, and startup continuation suppression remain required after complete
typed records and all guards are ready. No existing refusal is weakened to
manufacture that evidence.

## Diagnostic writers

Both Fenced and Resolved prohibit normal effects until eligible history clear.
The same prohibition now covers these metadata writers:

| Writer | Transaction-local behavior |
| --- | --- |
| `record_problem` | Refuse before replacing claim/delivery diagnostics. |
| `delivery_failed_with_kind` / `delivery_failed` | Refuse before either pending-allocation review or normal failure/backoff updates. |
| `delivery_deferred` | Refuse before updating destination-unavailable backoff. |
| `destination_binding_refused` | Refuse before replacing destination review state. |
| Shared allocation `mark_fence_in` | Refuse before replacing either problem or delivery-failure rows. |

The check and mutation share an immediate transaction. The formerly single
statement writers still have one write transaction and one owner command;
there is no extra owner round trip or durable commit. Existing ordinary job
behavior and missing-job/input validation semantics remain unchanged.

Clock-anomaly discovery (`missing_deadlines_between`, `missing_recorded_after`)
excludes marked jobs in SQL before returning candidates, while ordinary status
and retained facts remain readable within the already-open test owner. These
are diagnostic candidate queries, not source-fence or quota-release mechanisms.

Controls cover Fenced/Resolved × unfinished/committed, both problem stages,
both normal and pending-allocation failure branches, unchanged snapshots of all
retained tables, and an unmarked clock candidate that remains discoverable.
The existing ordinary writer controls remain regression coverage.

## Remaining and performance boundary

No startup traversal, typed-job validation sweep, schema change or per-history-job
quarantine probe is added. The guard is reached only by the listed writer calls;
the allocation helper operates on unresolved journal units. This is a code-path
assessment, not a startup or sustained-load measurement.

Typed persisted records and validation, startup/R04-4 continuation suppression,
derived admission/accounting predicates, narrow claim-object/private-name
fences and derived pre-quarantine NFS source-path holds remain prerequisites.
Complete offline proof/command/crash controls and successful restart/real
listener-to-store coverage remain before activation. NFS proof qualification is
still separate R04-5b work.

The coordinator's main stress runs with opt-in private raw stderr capture are
pending. Accept handling is a candidate; attribution awaits raw capture. The
stop failure remains release-blocking until explained; neither the stop fixes
nor this chunk claim attribution.

## Verification

Worker results are recorded below after execution. Native API/TLS/performance,
both SLES gates and independent review remain required. Emulated worker results
are supplemental and do not qualify a target or close a trace, RC or FR item.

Supplemental worker execution (2026-12-25): production and nfs-qualification
workspace/all-test-target compile and Clippy `-D warnings` passed using gate
SQLite flags. The final x86-64 emulated store suite passed **231/231**, with six
ignored benchmarks and two self-exec controls excluded
(`abrupt_exit_recovers_committed_work_from_uncheckpointed_wal` and
`separate_process_reopens_committed_acceptance`); excluded controls are not
counted as passed. All four new controls passed in that run, including repeated
persisted-marker reopen refusal. Runtime was 294.30 seconds. Rustfmt, diff,
199/199 trace mapping, trace-decision consistency and contract-fixture checks
passed; full OpenAPI conformance was not run. No native API/TLS/performance or
SLES result for this chunk is claimed.
