# Existing Rust TLS/admin suites under systemd (R02 / C)

Design only. C's full scope was approved 2026-12-08; the coordinator requested
this adapter design on 2026-12-14. Implementation follows independent review.
No service code, unit, real host, dependency or qualification status changes here.
`SD-GAP-TLS-ADMIN-SUITES` stays open. The #146 Python/OpenSSL observations remain
`SD-TLS-ADMIN-SUBSET`; they do not substitute for the existing Rust suites.

## What must actually run

Run the audited `file-mover` **tls integration test binary**, including every
`native_listener::` test in [tls_listener/mod.rs](../rust/crates/file-mover/tests/tls_listener/mod.rs)
and its [admin submodule](../rust/crates/file-mover/tests/tls_listener/admin.rs).
This includes TLS 1.2/1.3 certificate policy, native HTTP/audience isolation,
submission/replay/restart and custody, reload/rotation/stale queues, connection
budgets/operator reservation, TLS executor holds/shutdown exclusion, admin
sessions/CSRF/origin/history/search/actions/live events/password activation and
queued producer/admin capacity. Do not replace these with analogous Python checks.

The top-level [tls.rs](../rust/crates/file-mover/tests/tls.rs) in-process TLS
proofs and [client harness tests](../rust/crates/file-mover/tests/support/tls_harness.rs)
also run and appear in the manifest, classified `in-process` rather than falsely
claiming to launch a manager-owned mover. Every daemon created by a native/admin
fixture, including negative startups and competitors, must use the adapter.

Enumerate the actual audited binary with `--list --format terse` before execution;
record expected names, feature eligibility and binary hash. Compare exact executed
names/results afterward. Existing qualification-only feature returns remain
explicit `not-applicable: feature absent` on production artifacts, never counted
as that fault passing. Run those cases with qualification artifacts. Unexpected
ignore/filter/skip/missing tests or a detached fallback daemon fail the report.
The historical 35-test count is not a hard-coded replacement for this manifest.
API-suite admin scenarios outside this tls binary and manager abort/NFS matrices
remain separately named coverage; the implementation must not claim all API tests
ran merely because the admin submodule did.

## Current fixture and required seam

`Fixture` currently owns `Option<Child>`; `start_paused` builds environment,
truncates its private service log, spawns the daemon and waits for its readiness
line plus private health. `stop` uses the private CLI, then checks clean exit;
`refuse` spawns a negative startup and requires nonzero exit/no readiness.
Tests also directly inspect child id/try_wait and `/proc/<pid>`. The waits near
mod.rs:1041 and :1406 wait for daemon exit **after stop**; they are not crash
injection. Child::kill occurs only in refusal-timeout cleanup (near :299) and
Fixture::Drop (near :313). There are no crash/kill-fault tests in mod.rs/admin.rs.
The non-yielding-worker test checks shutdown exclusion while stopping. Wrapping only
`Fixture::start` would leave uncontrolled launches and break those checks.

Introduce a **test-only lifecycle handle** with Direct and Managed variants:
`start`, `id`, `try_wait`, `wait`, `cleanup_main`, `stop`, `refuse`, `restart` and
cleanup. Default Direct delegates to the same Child/commands as today. Replace
all fixture child operations, including direct accesses inside tests and admin
helpers, with equivalent handle operations. Preserve expected exit codes/signals,
PID observations, original app shutdown deadline and actual-worker exclusion.
A manager PID is not a Rust Child; do not manufacture an ExitStatus or wait on a
helper PID and call it service completion. Use an explicit test ExitSummary with
exit code/signal and its original manager/journal evidence.

A proposed lab-only environment switch, `FILE_MOVER_TEST_SERVICE_MANAGER`, points
to a private controller Unix socket. Unset means Direct; malformed/unreachable
means fail, **never silently fall back to direct spawn**. No production executable
reads this variable. An implementation scan must inventory every daemon-spawning
path and prove it selects the handle, including custom pause/CPU-hold env and
negative `.command().arg(config).spawn()` paths. Offline account/init/status/reload
commands remain actual CLI commands; they must not accidentally become units.

## Manager controller and privilege boundary

Extend the existing Python lab controller, using stdlib only. The Rust test binary
runs as the fixture service UID inside the same SLES chroot/PID/network namespace
used for the mover. The root controller in the **owned container only** performs
systemctl/unit staging through the approved 228 entry helper or modern manager.
No host systemctl, Podman socket or arbitrary-command capability is given to Rust.

Use a UID-restricted Unix socket with bounded length-prefixed JSON messages, one
request/response per connection, using Rust std UnixStream plus existing serde.
Proposed messages: register fixture, start, inspect, stop, cleanup-main, wait,
expected-refusal, collect and retire. Registration binds an opaque fixture token,
run nonce, test name, fixed audited executable hash and a config path below the
owned scratch root. The controller derives a unique `fm-notify-N.service` name.
Later operations require that token/unit and expected invocation identity.
Reject arbitrary unit names, executable/command strings, paths outside the root,
symlink substitutions, unknown fields and stale invocation IDs. Do not accept raw
shell snippets from the test. Wire-size caps are test-controller implementation
limits, not production protocol deadlines; specify and test them before coding.

The controller launches the mover **directly** as ExecStart/MainPID. The libtest
process is an external client, not a Type=notify wrapper. Keep NotifyAccess=main.
Use the current shared candidate renderer, >=246 `99-` terminate drop-in and
effective-value refusal, with 228 directive absence. Modern uses the prepared
chroot MountAPIVFS/BindLogSockets settings from #141/#146. Allocate scratch roots
on directly mounted filesystems, verify from actual service mountinfo and retain
bounded failure diagnostics; no product mount-safety bypass.

Preserve test-generated gate credentials and private account setup. Pass only an
allowlist of existing qualification pause/hold/index/rendezvous variables for
that test; reject ambient NOTIFY_SOCKET/WATCHDOG/PID injection. systemd supplies
its notify/watchdog environment. Keep passwords/cookies/CSRF/private keys in the
owned fixture and off control logs, argv and evidence. Use current private
account-stdin commands unchanged. No committed operational credentials.

## service.log / refusal.log capture on both managers

Use `StandardOutput=journal` and `StandardError=journal` on **both 228 and modern**.
Set `SyslogLevelPrefix=no` in the owned per-test drop-in on both managers and
verify that effective setting/profile. This disables `<N>` priority-prefix removal;
it does not disable 228's whitespace normalization described below. The shipped
candidate unit is unchanged.
Do not use StandardOutput=file: on 228 (added in 236), a shell redirection wrapper,
`journalctl -n`, `tail`, redacted excerpts or a previous run's log as a substitute
for the actual fixture files read by Rust. MainPID remains the mover.

Before each invocation, create fresh private service.log or refusal.log and a
separate capture ledger. Record boot ID and a pre-start journal cursor. Obtain
MainPID from the owned unit/fork evidence, including failed fast starts before GC.
Continuously export JSON journal records after that cursor, selected by **unit,
MainPID and invocation window**; never PID alone, never all records since boot.
Preserve cursor order, complete stored MESSAGE bytes and stdout/stderr records
without exporter trimming, pretty-print prefixes, ellipsization or redaction.
Stored MESSAGE is not a byte-identical copy of pre-normalization stdout on 228. Handle JSON binary byte arrays;
invalid/unsupported encodings fail capture. Actual cursor seek is done by the
journal API/CLI, not lexical comparison of opaque cursor strings.

The exporter publishes the **entire current invocation prefix**, atomically,
to the same file Rust reads. It never replaces it with only recent records.
Immediately before any test-side log assertion, synchronize export through a
known journal fence within the existing test budget. After actual process/stream
exit, finalize through an end cursor and re-export the entire invocation before
crediting the test. Keep full logs private; public reports carry only nonsecret
capture metadata and bounded sanitized diagnostics. The raw comparison file must
not have secrets stripped, or secret-absence assertions become meaningless.

A complete-capture ledger must establish both ends, selected invocation identity,
stream drain, record/byte totals, stable complete prefix and no known or uncertain
loss. Query journald's own diagnostics in the same boot/window **separately**:
suppression notices may not carry the service's PID/unit fields. Rate-limit
suppression, dropped/vacuumed/unreadable records, restarted collector, cursor loss,
undrained output or an exporter cap/timeout fail the test and report; no truncated
log is ever evidence of absence. Readiness alone is necessary but insufficient
proof that the rest of the invocation was collected.

Reject NUL/partial/line-max boundaries and unsupported record framing. Modern
`_LINE_BREAK` metadata identifies non-newline records; do not silently join split
parts or permit a split secret to disappear from a substring check. 228's stream
scanner can split at its compiled line limit **without that metadata**. Record
and validate the pinned profile's actual threshold/normalization behavior with a
synthetic service-output probe, and conservatively reject possible split records.
**Known 228 normalization:** its stream handler always applies `strstrip` to
stdout lines. Treat leading/trailing whitespace removal as a fixed profile
behavior, not uncertain capture loss that would reject every 228 invocation.
Accept this normalization **only for contains-style checks** whose secret/canary
needles are single-line, nonempty and have no leading/trailing whitespace. Register
and validate those needles before crediting an absence check; do not trim a test's
secret/value to make it eligible. Multiline, binary, byte-exact and whitespace-
sensitive assertions require a separately reviewed capture solution and fail as
unsupported here. The exporter still preserves MESSAGE exactly as stored, and
the planted-secret positive control must fail safely on both profiles.

Possible line splitting and rate-limit loss remain hard failures, including
unreported loss that cannot be ruled out. This normalization allowance does not
waive those guards. Never infer completeness just because a suppression field is
absent on 228. A source audit or planted-canary probe alone does not prove that
all later records were captured; unresolved fidelity needs a reviewed solution
before the adapter can qualify that profile.

Sources: [228 fixed trim](https://github.com/systemd/systemd/blob/v228/src/journal/journald-stream.c#L287-L295),
[228 line splitting](https://github.com/systemd/systemd/blob/v228/src/journal/journald-stream.c#L401-L408),
[228 priority-prefix parsing](https://github.com/systemd/systemd/blob/v228/src/journal/journald-stream.c#L247-L248),
[228 suppression message](https://github.com/systemd/systemd/blob/v228/src/journal/journald-server.c#L943),
[modern line-break enum](https://github.com/systemd/systemd/blob/v262/src/journal/journald-stream.c#L53-L58)
and [modern field table](https://github.com/systemd/systemd/blob/v262/src/journal/journald-stream.c#L286-L297).
These justify profile behavior/loss guards; they are not adapter execution evidence.

**Positive log witness before absence credit:** Running service.log must contain
the **current MainPID's real readiness line in that same file**, before any
secret/value-absence assertion is credited. Replace bare reads with a synchronized
checked-log helper; register private canary comparisons for a full finalized-log
recheck before the test is accepted. Empty/stale files cannot pass. A known secret
in current service output must remain in the raw file and cause a safe failure,
never be redacted into an apparent pass.

For a genuinely failed pre-READY invocation, a READY prerequisite and
`!contains("Ready on")` cannot both hold. Do not fabricate a readiness line:
that absence assertion is **never standalone refusal evidence**. Require the
same refusal.log to contain the expected positive failure diagnostic, complete
capture through actual nonzero exit and the unit/PID/cursor ledger. Keep the
existing no-READY assertion as an additional guard. Without these positive
failed-invocation witnesses the case fails, even if Rust's substring assertion
would pass on an empty file. A paired successful start uses its own readiness-
witnessed service.log; it must not lend READY to the refusal invocation.

Portable design-contract tests in `test_systemd_suite_adapter_design.py` model
this boundary with temporary full log files: current-output secret detection,
stale/empty witness rejection and loss rejection. They are not a live exporter
implementation or real-manager evidence. Implementation must repeat those controls
against the actual controller export path, including a qualification-only emitter
that plants a synthetic secret in MainPID output and proves the original log
assertion fails on both managers, without publishing the canary value.

## Lifecycle semantics and special cases

- **Start:** stage unit/config/env, reload, verify definition/effective policy,
  record a journal cursor, start asynchronously. Require the correct MainPID,
  READY for this invocation, current readiness log and existing private-health
  check within the test's existing budget. No READY from a prior invocation counts.
- **Inspect/wait:** report exact service PID and terminal state from PID-scoped
  journal/receipts; preserve evidence before unit GC clears ExecMain fields.
  A command exit, disappearance from `show`, MainPID=0 or expired timeout alone
  is not successful service/worker settlement.
- **Stop:** existing tests still issue their private stop command and inspect its
  result/deadline. The adapter waits for the corresponding clean process exit,
  exactly one STOPPING and no new invocation. A separate manager-stop operation
  is used only where the test asks for it; do not silently add an early SIGTERM.
- **Restart:** stop, wait for actual exit/cgroup/guard constraints, then start
  again. This is stop-then-start, not crash recovery. Sessions still reset and
  custody remains under the same existing rules.
- **Cleanup-main:** replace only the existing refusal-timeout and Drop cleanup
  calls. It is not a test fault or evidence of crash/surviving-worker recovery.
  Collect failure evidence and settle owned unit/process cleanup before removing
  fixture data; no new kill-fault case is introduced by this seam.
- **Negative startup/competitor:** manager-owned unit, nonzero exit, no READY,
  same expected diagnostic/no-effect assertions. Collect the failed invocation
  before any restart/GC; a successful shell/systemctl job is not refusal evidence.
- **Panic/Drop:** bounded best-effort controller request, never panic in Drop.
  The controller must finalize failure evidence and verify workers actually exited
  before deleting fixture data. Uncertain surviving processes/core outcomes retain
  owned resources and fail the report; never recursively delete live custody.

**Lab-only per-test override — USER APPROVED 2026-12-14:** negative startup attempts
exit nonzero; Restart=on-failure would launch unrequested competitors after those
expected failures. This is the narrow approved reason, not a claim that the
existing suite contains crash/restart faults. The coordinator relayed the user
approval on 2026-12-14; it applies only to owned lab test fixtures. Install a separate owned per-test drop-in
with `Restart=no` and the capture-only `SyslogLevelPrefix=no` setting above;
read them back and record this profile for these cases. Preserve all other candidate settings, including notify/stop-timeout/exclusion. This does
not mask a vendor drop-in or alter the shipped candidate. The existing notify
matrix separately proves Restart=on-failure/RestartSec/rate limits. This suite
would qualify managed functional fixtures **with that documented override**, not
reprove automatic-restart policy in every Rust case. Owner approval of this
override is recorded; adapter design review still precedes implementation.
If exact candidate restart behavior is required
per test, revise the affected fixture protocol rather than weaken assertions or
silently skip those cases. The override is not a production restart decision.

## Execution and evidence

Use the existing pinned 228 and modern images; no new image/dependency. Four
manager/profile reports (228/modern x debug/release), each running both production
and qualification **audited test binaries** and their matching executable/fixtures.
Extend gate artifact retention to include those test binaries/hashes if not already
retained. Missing artifacts fail; do not compile a different suite in the manager
and label it gate evidence. Adapter Rust changes require both fresh SLES gates.

Keep current in-binary concurrency cap and client timeout scale. Controller
operations must interleave across distinct fixtures without blocking one long
wait ahead of all status/stop requests. All existing acceptance time/resource
bounds stay unchanged; controller startup work consumes existing fixture budgets.
If those budgets cannot contain measured manager staging, report a focused review
question before changing them, not an automatic timeout extension.

Per report retain manager version/image digest/NEVRAs, source/driver/test/service
hashes, selected profile/features, full expected/executed test manifest and results.
Per fixture retain test name, unit/token hash, invocation/MainPID, effective unit
and stop/restart profile, parser diagnostics, READY/STOPPING order, start/stop/exit
reason and cgroup completion. Preserve bounded secret-safe failure logs and raw
private fixture evidence only within its existing access boundary. Do not put
request bodies, credentials, environment dumps or cookies in public reports.

## Tests and closure

Portable adapter/controller tests: default Direct compatibility, explicit selection
and no fallback, invalid/token/stale-invocation refusal, UID/path/unit confinement,
bounded framing/errors, start failure, unit GC, signal/exit mapping, duplicate
operations, concurrent waits, pause env propagation and non-panicking cleanup.
Confirm every daemon launch uses the seam and `/proc` observations use MainPID.

Real-manager acceptance: all applicable existing tls/native/admin tests run under
the adapter on the four profiles with both artifacts. Retain positive and negative
startup, private stop, stop-then-start restart, reload, executor hold/shutdown and
admin session/action cases. Prove an injected manager/controller/startup failure
makes the originating Rust test and matrix fail; a missing test or leaked daemon
also fails. An adapter pass never excuses a flake; instrument and rerun with the
original assertion, keeping failed evidence.

Close SD-GAP-TLS-ADMIN-SUITES only after independent review of the exact manifest,
manager-owned invocation proofs, four complete report sets and explicit profile
limits (including any reviewed Restart override). No partial Python subset or
merely launching libtest under systemd meets this criterion. CTL-011/012, watchdog
abort/collector privacy, target/NFS and all FR gates remain separately open.

Suggested implementation slices after review: lifecycle handle + default-mode
compatibility; owned controller/provisioning and one real fixture; migrate every
native/admin direct lifecycle use and negative path; four-profile run/evidence
closure. A missed special case is a blocker, not an implicit exclusion.
