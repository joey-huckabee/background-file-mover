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
Tests also directly call child id/try_wait/kill/wait, inspect `/proc/<pid>`, and
exercise a live worker after the coordinator begins stopping. Wrapping only
`Fixture::start` would leave uncontrolled launches and break those checks.

Introduce a **test-only lifecycle handle** with Direct and Managed variants:
`start`, `id`, `try_wait`, `wait`, `kill_main`, `stop`, `refuse`, `restart` and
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
Proposed messages: register fixture, start, inspect, stop, kill-main, wait,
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
- **Restart:** settle actual exit/cgroup/guard constraints before the test's next
  start. Sessions still reset; transfer/custody state remains under existing rules.
- **Kill-main:** signal only the mover MainPID when Child.kill formerly did so,
  then preserve surviving workers/exclusion. Do not substitute `systemctl stop`
  of the whole cgroup, which changes the fault. Cleanup is a separate operation.
- **Negative startup/competitor:** manager-owned unit, nonzero exit, no READY,
  same expected diagnostic/no-effect assertions. Collect the failed invocation
  before any restart/GC; a successful shell/systemctl job is not refusal evidence.
- **Panic/Drop:** bounded best-effort controller request, never panic in Drop.
  The controller must finalize failure evidence and verify workers actually exited
  before deleting fixture data. Uncertain surviving processes/core outcomes retain
  owned resources and fail the report; never recursively delete live custody.

**Proposed test-lifecycle override for review:** existing Rust cases explicitly
control crash/restart and negative-startup attempts; automatic Restart=on-failure
would create unrequested competitors. Install a separate owned per-test drop-in
with `Restart=no`, read it back and record this profile for these cases. Preserve
all other candidate settings, including notify/stop-timeout/exclusion. This does
not mask a vendor drop-in or alter the shipped candidate. The existing notify
matrix separately proves Restart=on-failure/RestartSec/rate limits. This suite
would qualify managed functional fixtures **with that documented override**, not
reprove automatic-restart policy in every Rust case. Reviewer must approve this
adaptation before implementation; if exact candidate restart behavior is required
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
startup, private stop, explicit crash/restart, reload, executor hold/shutdown and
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
