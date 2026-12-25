# R04-5a Slice 3: quarantine refusal is not daemon failure

This is the review follow-up to #183, not record activation. Foundation
validation still refuses nonempty custody records. The new error policy is
needed before accepted records can exist: a normal-effect guard refusing one
job must not shut down the entire service.

## Job-result persistence

All eight delivery-thread result writers now use `effect_failure::Write::persist`:
problem recording, destination-binding refusal, capacity backoff, deferral,
generic delivery retry, retained-deletion result, destination-cleanup result
and source-cleanup result. The helper receives the real Store result:

- Success continues normally.
- `StoreError::Quarantined` ends/skips that work item without a replacement
  write, retry, failure latch or stop request. Existing custody facts remain.
- Every other error retains the existing static failure-stage code, detailed
  logging and lifecycle failure request. It still produces a nonzero service
  result; this is not general storage-error suppression.

Cleanup loops may finish the current bounded round on a refusal and discover
other work on the next tick. Per-job automatic/source-cleanup and delivery
eligibility matches also explicitly skip Quarantined. Their current Store
queries ordinarily return false for marked jobs; the explicit arms keep a
future typed refusal from being promoted into a daemon failure.

The helper's lifecycle control exercises every writer variant: success,
quarantine without setting stop, subsequent requested clean stop, genuine
corruption failure, and quarantine after that failure. The latter must not
clear or replace the original failure. This is a concrete lifecycle-result
control, not an assertion that one job's refusal erased another failure.

Logging still uses the same static stage codes and sanitized structured detail;
the legacy stderr sentence is consolidated to job ID, stage and error. No raw
capture setting or public response vocabulary changes.

## Other request_failure callers audited

| Caller group | Current handling / reason unchanged |
| --- | --- |
| Cancellation settlement; retained/destination/source/delivery discovery | Batch SQL excludes markers. No per-job `require_normal_effects` result escapes these queries. SQL/corruption/queue errors remain fatal after the existing stop check. |
| Automatic/source cleanup and delivery eligibility | Explicit per-job Quarantined skip before the generic fatal arm. |
| Eight job persistence writes | Shared policy above; no remaining direct promotion of their Quarantined result. |
| InstanceGuard validation | Instance/exclusion I/O failure, not a job Store refusal. |
| Producer claim-thread exit guard | Unexpected thread exit, not a request error. `handle_submission` handles Store refusals as responses and timer `pass` returns no propagated Result; a Quarantined response does not exit the loop. |
| Worker startup/readiness channels, observer and joins | Thread start, unexpected exit, disconnect or panic. No normal per-job Store-error conversion at these failure calls. |
| Control listener | Fatal I/O accept policy after the transient-error classifier; not a Store result. |
| Reader monitor/worker | Panic or unhealthy SQLite connection; the unhealthy-connection latch is independent of an individual query's result. |
| Source-space worker | Sequence exhaustion or unexpected thread exit/panic, not a quarantined job. |
| TLS executor and watchdog lifecycle | Executor supervision / invalid or incomplete progress registration, not normal-effect persistence. |
| Startup error / supervisor disconnect | A refused startup still fails closed. `allocation_recovery.rs` propagates Store errors from `mark_allocation_fence`, `mark_pending_allocation_fence`, `finish_allocation_reconciliation`, `attach_recovered_claims`, `receipt_claim_allocation`, and `finish_claim_allocation_retirement`. This handling must be reviewed together with startup-continuation suppression before activation: the [startup guard](CUSTODY-STARTUP-GUARDS.md) prevents marked jobs entering those calls; unexpected storage errors still fail closed. |

This audits the current production `request_failure` call sites, including
indirect claim-thread exit. It does not claim future code is automatically
covered. Typed-record activation still requires the full actor/startup matrix.

## Every open path, with pending WAL

The #183 persisted-marker control now covers Store `open`, `open_read_only`,
`open_for_history_clear`, both `check_compatibility` initialize settings,
StateInspection `open`, and the daemon's `open_current_with` visitor path.
Every path refuses twice for unfinished/committed × Fenced/Resolved markers.
The visitor must never run. This remains restart-refusal evidence, not successful
post-restart quarantine operation.

A second variant reuses #168's pending-WAL pattern: disable close checkpoint and
autocheckpoint on the test owner before writing opaque markers, then close it.
No writer remains to hide a refused opener's accidental close checkpoint. WAL
must contain committed frames. Every refusal preserves both main-file and WAL
bytes, as well as all retained table rows. With checkpointed state and no WAL,
SQLite may create an empty bookkeeping WAL; the control allows absent/empty
only, never new frames or changed main bytes. No schema or startup work changes.

## Verification and limits

Worker execution is recorded below after completion. Native suites, both SLES
modes and independent review remain coordinator work. No trace, RC or FR status
closes. Accepted persisted formats, successful restart, startup continuation,
accounting and source-object/path guards remain before activation.

Supplemental worker execution (2026-12-25): both-mode workspace/all-test-target
compile and Clippy `-D warnings` passed with gate SQLite flags. The lifecycle
policy control passed in each emulated build (eight writer variants). The
expanded store control passed all 112 reopen attempts in 32.38 seconds in the final fresh run.

A production emulated library run was **not green: 191 passed / 6 failed**
(297.52 seconds). Five failures were missing `FILE_MOVER_TLS_FIXTURES` setup.
After generating disposable fixtures with the existing OpenSSL/Python helper,
all seven reload controls passed (including those five); no skip mode was used.
The sixth failure was
`systemd_notify::tests::abstract_socket_and_pre_ready_failure_never_announce_ready`,
receiving WouldBlock after its five-second deadline. It reproduced alone on
this branch and on unchanged main `a2d81e91` under the same emulator (5.78/5.51
seconds). The notifier source is unchanged; the test/deadline are not relaxed.
This baseline comparison does not establish the underlying cause or replace
native verification. The failed broad run remains failed; separate reruns are
not combined into a fabricated full-suite pass.

Rustfmt, diff, 199/199 trace mapping, trace-decision consistency and contract
fixture checks passed. Full OpenAPI conformance was not run. Native API/TLS,
SLES and performance evidence for this follow-up are not claimed.

The serial baseline comparison reused build outputs. A subsequent production
recheck selected zero tests and was excluded. All four project crates' build
outputs were then removed and both-mode workspace/all-test targets rebuilt
before final focused execution; the final runner asserts the explicit expected
selection counts instead of accepting zero-test success. The baseline worktree
was removed. No shared-output performance comparison
or zero-test result is counted as evidence.
