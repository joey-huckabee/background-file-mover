# Systemd 228 integration: readiness, stopping, liveness and restart

Design only, requested by the user 2026-11-30. **Review and user approval are
required before implementation.** This addresses approved backlog D12,
[L2-CTL-011/012](TRACE-L2.md), not deployment authorization. No runtime, unit,
manager, host, credentials or operational state changes in this PR. All release
gates stay open; production NFS is disabled.

## Baseline and evidence boundary

The current [candidate unit](../scripts/bundle/file-mover.service.in) uses
`Type=simple`, `Restart=no`, `KillMode=control-group`, `SendSIGKILL=no`, and
`TimeoutStopSec=75`. Its journal, account, capability, no-new-privileges and umask
settings remain. Installation and boot activation still require separate user
approval; see [offline install](OFFLINE-INSTALL.md#optional-systemd-activation),
[supported deployment](SUPPORTED-DEPLOYMENT.md), and
[increment 169](RUST-INCREMENT-169.md).

Read the retained evidence as separate outcomes, not one blanket pass:

| Retained evidence | What it establishes and what it does not |
|---|---|
| [228 lifecycle](RUST-SYSTEMD-228-LIFECYCLE-EVIDENCE.json), run `systemd-20261018T070942Z-d22d7cb1` | Passed selected lifecycle cases with a Leap 42.3 systemd 228-equivalent manager and pinned SLES service userspace. Not this notify/watchdog design or the exact vendor SLES manager RPM. |
| [Restart](RUST-SYSTEMD-RESTART-EVIDENCE.json), run `systemd-20261018T144555Z-aa983032` | Passed two selected hard-NFS incomplete-stop/repeated-start/restoration cases. Finite lab evidence, not production NFS, RPC settlement, reboot or persistence qualification. |
| [Bootstrap controls](RUST-SYSTEMD-228-BOOTSTRAP-CONTROLS-EVIDENCE.json) | Passed bounded fixture ownership/refusal/cleanup controls. No authorization to modify another host's cgroups. |
| [Preflight](RUST-SYSTEMD-228-PREFLIGHT-EVIDENCE.json), [private recheck](RUST-SYSTEMD-228-PRIVATE-RECHECK-EVIDENCE.json) | BLOCKED, not lifecycle passes. |
| [Setup failure](RUST-SYSTEMD-228-SETUP-FAILURE-EVIDENCE.json), [lifecycle failures](RUST-SYSTEMD-228-LIFECYCLE-FAILURE-EVIDENCE.json), [access investigation](RUST-SYSTEMD-228-ACCESS-EVIDENCE.json) | Failed/setup/access history, preserved without qualification credit. |

The [lifecycle lab](SYSTEMD-LIFECYCLE-LAB.md) describes the controlled fixture and
its broader cgroup bootstrap boundary. It is not a host installation procedure.
[Increment 170](RUST-INCREMENT-170.md) and the
[D12 backlog](TRACE-DECISIONS.md#approved-backlog) retain these obligations.

#134 now distinguishes error shutdown from clean stop: first failure reason and
first monotonic deadline survive later stop requests; daemon error exit is 1,
clean requested exit is 0, and an observed unsuccessful lifecycle command exits
2. See [the stop-site audit](TRANSIENT-SQLITE-BUSY.md),
[Lifecycle](../rust/crates/file-mover/src/control.rs), and
[service shutdown](../rust/crates/file-mover/src/lib.rs). A retry budget cannot
interrupt a Store call already blocked on its owner or kernel.

## Compatibility checked against v228

Use upstream **v228** sources, plus actual target-manager tests; modern manual
pages are not the authority for this design. Vendor backports must be tested.

| Feature | v228 boundary |
|---|---|
| `Type=notify`, `NotifyAccess=main`, `READY=1`, `STATUS=`, `STOPPING=1`, `WATCHDOG=1` | Supported. The sender is the daemon process, not a spawned notification helper. |
| `WatchdogSec`, `Restart=on-failure`, `RestartSec` | Supported service settings. |
| `StartLimitInterval`, `StartLimitBurst`, `StartLimitAction` | Use these spellings in **[Service]**. Do not use modern `StartLimitIntervalSec` or move them to [Unit]. |
| `WatchdogSignal` | **Absent** in v228. The watchdog uses SIGABRT; changing `KillSignal` does not select its abort signal. |
| `TimeoutStartSec=0` | Disables the manager's startup timeout; proposed below to avoid imposing a new limit on healthy full-state validation. |

Versioned references: [service manual](https://github.com/systemd/systemd/blob/v228/man/systemd.service.xml),
[notification manual](https://github.com/systemd/systemd/blob/v228/man/sd_notify.xml),
[actual directive parser](https://github.com/systemd/systemd/blob/v228/src/core/load-fragment-gperf.gperf.m4),
[service state machine](https://github.com/systemd/systemd/blob/v228/src/core/service.c),
and [kill implementation](https://github.com/systemd/systemd/blob/v228/src/core/unit.c).
Do not add notification barriers, runtime watchdog extension, timeout-extension
messages or newer kill/restart directives to a 228 implementation.

## Readiness and startup failure

The daemon captures notification environment only for a normal service run,
before creating its threads. Account/status/stop/inspection/transfer/internal
worker commands never start a notifier. `NOTIFY_SOCKET` unset means a no-op:
no notifier thread/socket, no progress registry work, and today's exact console
stdout readiness and stderr bytes remain unchanged. Enabling integration is
through the manager environment/unit, not a new JSON config block or protocol.

Commit the Ready transition only after all of the following have succeeded:

1. Configuration and credential/policy validation; guarded state checks and
   instance/worker-epoch admission, with no competing surviving owner.
2. Full writer startup validation and all ReadStore connections ready.
3. Source enrollment/bootstrap and the claim/delivery/observation workers ready,
   including source-space supervision when enabled.
4. All configured native producer, admin and private operator listeners bound
   and activated; TLS policy, executor threads and admin prerequisites ready.
   For prototype/native HTTP, the corresponding loopback listener is ready.
5. Reactor service state committed Running, with progress probes registered and
   no stop/failure already ordered. Listener activation must be acknowledged;
   binding a socket alone does not suffice.

This uses the existing readiness boundary in `serve_inner`, adding any explicit
worker-ready acknowledgements needed to prove it. The stdout `Ready on ...` line
is kept, including outside systemd; notification is additional manager evidence,
not permission to change the line or bypass a prerequisite.

One accepted Ready transition schedules exactly one datagram, with exact bytes
(no terminating NUL or newline): `READY=1\nSTATUS=Ready`. A failed startup before
that transition sends **no READY**, unwinds ownership normally and exits nonzero.
A stop ordered before Ready suppresses Ready, never manufacturing readiness to
complete a start job. A failure after a genuinely committed Ready transition
is an ordinary error stop, not retrospective proof that startup failed.

Readiness and first stop are ordered under the existing lifecycle boundary;
the notifier consumes an ordered, bounded phase record. It discards unsent
Ready when stop has already superseded it, never reconstructs a Ready from a
console line, and never retries an old generation after shutdown. A race at the
actual send is covered by tests: notifications must describe an ordered real
Ready-then-Stopping transition or Stopping without Ready, never Stopping-then-Ready.
No filesystem/socket I/O runs while holding the lifecycle mutex.

If a notify send fails, the application does not fail an admitted transfer or
fall back to a false ready mechanism. The manager can remain activating. Report
one bounded, secret-safe local diagnostic and retain counters; retry only the
current still-valid phase at a bounded cadence. Successful send proves kernel
submission, not that the manager has accepted readiness. The lab must check the
manager's observed transition and PID identity.

Propose `TimeoutStartSec=0`: retained-job limits have no upper bound and full
writer validation can legitimately take a long time. A fixed new startup cutoff
would repeat the read-pool design's rejected healthy-large-state outage. A
storage-blocked start remains activating, with local status where available;
operator investigation/stop remains possible. Startup watchdog coverage is **not**
claimed. A finite startup limit is a separate user decision after measurement.

## First stop and the existing deadline

Signal stop, local operator stop and `Lifecycle::request_failure` all publish
one first-stop event. Send `STOPPING=1\nSTATUS=Stopping` for a clean stop, or
`STOPPING=1\nSTATUS=Stopping after service failure` if already failed. A later
failure still stays in lifecycle status/exit accounting even if the clean
Stopping message was already sent. At the original deadline, an optional once-only
`STATUS=Shutdown incomplete; preserve original state` may update the manager.
All text is fixed, without job names, paths, credentials, tokens or error payloads.

Publishing stop is constant-time memory work under the lifecycle mutex; sending
happens outside it. Repeated stop requests/signals never reset the application's
first deadline. Notification work cannot delay admission closure, actual child
reaping, reader shutdown or guard release. Guard/epoch ownership stays until all
custody-bearing threads/children actually exit, even past the deadline.

In v228, STOPPING changes a running service to its stop state and arms the stop
timer; that state no longer runs the service watchdog. See the versioned
[service state machine](https://github.com/systemd/systemd/blob/v228/src/core/service.c).
Before READY, v228 records STOPPING but does not take that running-service
transition or arm that stop timer merely from the notification. With the proposed
startup timeout disabled, an incomplete pre-ready application stop can therefore
remain activating. The application's original stop deadline, status and guard
exclusion still apply. Test this explicitly; never send a false READY to force a
manager transition. A separately authorized manager stop is a distinct stop job.

Stop heartbeats on the first stop; never keep sending WATCHDOG to disguise a
hung shutdown. `TimeoutStopSec=75` remains appropriate only for the default
60-second application budget; provision a manager timeout at least 15 seconds
above the actual configured budget. These are independent clocks. No timeout
extension is sent, and no final SIGKILL is enabled.

The manager may mark stop timed out while uninterruptible workers remain.
`ShutdownIncomplete` and a held guard remain authoritative; a manager timeout
or restart job is not worker-exit proof. A timeout is not a clean stop merely
because a later application exit code is 0. No global `ExecStop=file-mover
--stop ...` is added: a failed contender must not stop another unit/manual owner.

## Liveness contract and progress instrumentation

Recommendation for the future qualified candidate: **watchdog on, 120 seconds**.
Evaluate progress at least once a second; send `WATCHDOG=1` every 30 seconds
(one quarter of the manager interval), only when every required component is
healthy. Use a 60-second local progress-freshness window (half the interval).
The 120-second profile is a recommendation awaiting user approval, not a
measurement or a new producer/read/TLS operation deadline.

A notifier's own timer is **never** a progress witness. Each monitored loop owns
its probe and advances it only after an actual loop/poll/operation boundary.
The notifier reads a bounded set of atomic sequences/phases and monotonic ages;
it cannot write another component's progress. No SQL, payload traversal, logging
sink lock or blocking component mutex is taken during evaluation. A panic,
unexpected exit, frozen counter or inconsistent snapshot makes that component
unhealthy. Registration and retirement are explicit; a disappeared required
worker is not silently removed to restore health.

| Component | Progress witness and idle handling | Stalled / exception |
|---|---|---|
| Main reactor | A reactor task acknowledges a monotonic probe at most once per second while serving/accepting and driving watches. | A starved/non-yielding reactor cannot acknowledge. A separate std timer cannot substitute. |
| Claim coordinator | Producer completion, actual retry-pass/visit boundaries and timed queue-wait returns. Instrument actual supervised-child polling, not a second timer. | A stuck dispatcher, mutex, Store wait or child supervisor loop becomes stale. FIFO traffic alone cannot refresh a missing timer-pass witness indefinitely: track the due-pass scheduling checkpoint separately. |
| Each configured delivery coordinator | Discovery/eligibility completion, actual session IPC/progress-drain and child-exit polls, or the idle scan returning. | Being assigned a job is not perpetual health. Blocking in a Store call or a frozen session supervisor loses freshness. |
| SQLite writer owner | Completed command boundaries and actual idle receive-timeout returns, using a bounded idle poll instead of indefinite recv. | A blocked command/transaction does not get renewed by its waiting caller or the notifier. A legitimate runtime command over 60 seconds can trip the profile; qualify large-history operations before enabling it. |
| Observation/action thread | Completed dispatch or an actual idle receive-timeout return; actions remain on the writer. | No notifier-side health query queues more work to conceal a blocked action/Store wait. |
| Each ReadStore reader | Actual idle-poll/query completion and connection-health checks. | The existing one-second transaction budget remains; a stuck call that does not return is unhealthy. |
| Both TLS executor threads | Actual executor poll/tick/completion boundaries from inside each current-thread runtime, even when idle. | Queued jobs or a healthy other executor cannot excuse a frozen/non-yielding executor. No change to TLS protocol deadlines or job reservations. |
| Private lifecycle/control loop | Actual accept/idle poll completion, independent of SQLite and transfer mounts. | A separate notify thread cannot mask an unresponsive control loop. |
| Enabled source-space supervisor | Actual probe supervisor polls or idle receive-timeout returns. | Same supervised-child/storage exception as below, never a free-running timer pretending an operation returned. |

The due-pass witness records scheduler state, not a deadline for completing a
whole producer item. A due pass may wait for the one active producer's real
operation; fresh supervised-operation checkpoints keep that wait honest. On
producer completion, the next dispatch boundary must acknowledge the due pass
before another producer item. A genuinely executing retry pass uses its actual
visit/child-wait checkpoints. Neither a large multi-file producer nor an in-flight
storage operation is declared dead merely because a pass has not finished.
Test a deliberately skipped due-pass dispatch separately from a live long item.

Storage and copying require an explicit distinction:

- **Long copy/verify:** never measure liveness by whole-file completion or a
  fixed bytes-per-second threshold. Existing child progress is observed in
  `delivery_worker::Session::observe_progress` while `Session::read` polls the
  receipt channel. The copy and verification callbacks report measured bytes.
  Continue validating the *supervisor's* real loop progress throughout a large
  operation. Child progress supplements diagnostics; it is advisory and may
  drop, so missing one report is not proof of a hang.
- **Hard-NFS or slow filesystem wait:** if the actual supervisor continues its
  stop/child/IPC checks while the child is waiting in storage, consider this
  **storage-degraded, supervisor-live**, not a watchdog failure. Do not kill a
  legitimate long copy solely for lack of byte progress. This deliberately does
  not promise detection of every child-internal hang: a stuck payload child
  whose supervisor still runs cannot safely be distinguished from arbitrarily
  slow storage by a time threshold alone. Ask the user to approve this scope.
- **Blocked Store call:** caller and writer checkpoints can stop advancing;
  neither busy-retry sleeps nor notifier ticks count as completion. A sustained
  local DB/owner stall is a watchdog candidate, not proof of database corruption.
  #134's retry budget still cannot preempt that call. Uninterruptible local I/O
  may survive even the watchdog signal; the guard must continue excluding reuse.
- **Qualification:** instrument the actual `payload::exchange` and delivery
  session polling paths, including child drain/reap waits. If any existing wait
  cannot produce honest supervisor checkpoints without changing an operation
  deadline or custody semantics, stop and return the blocker for design review.
  Never add a generic timer that labels a blocked worker healthy.

The 60-second freshness margin is comfortably above the measured fixture's
individual child exchanges and multi-second replays, while allowing scheduling
slack. It is not proof for all hardware. If a probe stops just after a heartbeat,
further heartbeats can still be allowed until its freshness expires. Manager
expiry is 120 seconds **after the last accepted ping**, so detection can approach
180 seconds from last component progress, plus scheduling delay. There is no
hard real-time guarantee. On failed health evaluation, withhold pings and emit
one fixed local diagnostic/STATUS identifying only the component class/index;
do not send a false WATCHDOG or automatically retire a required probe.

A stale-probe decision alone must **not** call request_stop/request_failure or
send STOPPING first: that would disable the v228 watchdog before it could act.
It only withholds WATCHDOG and reports degraded health. An independently detected
actual fatal error still follows #134's error-stop path and exit accounting.

Stop notifications/deadlines take precedence over health evaluation. A deliberate
clean stop is not converted into a watchdog failure merely because workers are
now draining; the original incomplete-shutdown behavior applies.

## Notification implementation (no new crates)

Propose one daemon-local std thread that evaluates probes and sends notifications.
It holds **no InstanceGuard, payload, Store, account or TLS custody**, and never
performs work on behalf of transfers. Lifecycle phase records use fixed bounded
storage; heartbeat/status updates coalesce rather than queue indefinitely.
Recheck health and stop state immediately before each heartbeat send, so a stale
queued ping cannot extend the manager's view of health. Startup/shutdown events
have ordered priority over optional STATUS text. No per-file notify events. Probe storage is fixed after startup from the
validated worker/reader counts, not a map that grows with jobs or requests.

Use `std::os::unix::net::UnixDatagram`, CLOEXEC/nonblocking operation and std Linux
`SocketAddrExt::from_abstract_name` / socket-address APIs for `@name` (leading NUL
in the kernel address). Absolute pathname sockets are also supported. Bound and
validate the captured OS-string address against Unix address length; reject
empty, relative or malformed values without printing their contents. Do not
assume UTF-8 or turn `@` into a literal filesystem filename. The environment is
manager-provided, not a credential pathname; never create, chmod, unlink or repair
its endpoint. See the v228 [notification implementation](https://github.com/systemd/systemd/blob/v228/src/libsystemd/sd-daemon/sd-daemon.c).

Capture `WATCHDOG_USEC` as checked positive microseconds, and honor optional
`WATCHDOG_PID` only when it matches the daemon PID. Missing watchdog interval or
a foreign PID disables watchdog sends, not readiness. Invalid values produce a
single generic diagnostic and no invented heartbeat policy; if the manager
expects a watchdog it can fail the service. Derive cadence from the negotiated
interval; do not send a hardcoded 30-second cadence to a shorter lab interval.
The proposed 120-second profile must be qualified; arbitrary short intervals
have no implied support guarantee. See [v228 environment semantics](https://github.com/systemd/systemd/blob/v228/man/sd_watchdog_enabled.xml).

Explicitly strip `NOTIFY_SOCKET`, `WATCHDOG_USEC` and `WATCHDOG_PID` from spawned
worker/helper Command environments. Do not mutate process-global environment
after threads start. `NotifyAccess=main` remains a manager-side safeguard;
notifications come from a thread in the coordinator's own process, never a
child process, shell, `systemd-notify` executable or libsystemd dependency.

WouldBlock, missing/refused socket, permission failure and other notify errors
are best-effort diagnostic failures, never transfer failures. No unbounded retry
queue or synchronous notification on claim/copy/delivery paths. This is a local
best-effort rule, not immunity from the configured manager: lost notifications
can still cause manager startup/watchdog failure and an abort/restart. That case
uses exactly the same custody protections as any watchdog failure. Even pathname
resolution/connect is confined to the notifier, since a malicious/misconfigured
path can block despite nonblocking datagram I/O. Propose at most **250 ms total**
notifier drain during shutdown, capped by remaining shutdown time. If it is stuck,
process exit ends it; it owns no custody and cannot delay guard-bearing joins.
This new auxiliary-thread drain policy needs the user's approval below. No
notification barrier or manager acknowledgement is invented.

## Restart and custody

Recommend `Restart=on-failure`, `RestartSec=5`, three starts per 300 seconds.
These are manager policy settings, not producer retry delays or a new service
operation timeout. Prompt clean operator/signal stop exits 0 and does not
restart; #134 error stop exits 1 and is eligible; watchdog failure is eligible.
An explicit manager stop suppresses automatic restart. Timeouts and fatal
signals are failures, not clean exits. See the v228
[restart policy](https://github.com/systemd/systemd/blob/v228/man/systemd.service.xml).

Keep the v228 watchdog's **SIGABRT**. Do not propose `WatchdogSignal=SIGTERM`,
which 228 does not support. With `KillMode=control-group`, abort can affect the
unit's other processes too; do not assume only the main PID dies. Keep
`SendSIGKILL=no`: it disables final SIGKILL escalation, not the initial watchdog
abort. Propose `LimitCORE=0` to suppress ordinary file core dumps, without
changing the abort failure result. It is **not** a complete secret-exclusion
policy: Linux can ignore that limit for a piped core collector (see the
[kernel coredump path](https://github.com/torvalds/linux/blob/v4.4/fs/coredump.c)).
Before enabling the watchdog on a real target, separately approve and qualify
its dumpability/collector policy so an abort cannot export credential memory.
No host-wide collector or sysctl change is authorized here. Validate signal/result
behavior on the actual 228-equivalent lab manager and later the vendor target. Versioned [kill semantics](https://github.com/systemd/systemd/blob/v228/man/systemd.kill.xml)
and [abort/cgroup implementation](https://github.com/systemd/systemd/blob/v228/src/core/unit.c)
are the basis; no signal handler attempts recovery, database writes or source deletion.

After abort, retain original state, receipts, WAL and files. Source claims,
allocation/publication uncertainty and missing receipts reconcile on a normal
same-state startup, or refuse safely. A TCP close/manager failure is not rollback
or cancellation proof. Confirmed 202 replay still requires custody validation.

A restart delay is **not** proof that all old processes or I/O have exited.
Systemd may attempt a new ExecStart while old children remain. Every contender
must acquire the existing instance/worker-epoch/source exclusion **before**
SQLite, payload effects or READY. If any recorded old process/thread still owns
custody, the new attempt refuses nonzero. Do not add adoption, kill-by-PID,
stale-socket repair, lock removal or state replacement. Killing the coordinator
cannot make an unfinished worker safe to replace; a storage-blocked worker may
survive the abort and keep the restart blocked indefinitely.

When the start limit trips, expect a failed unit with a repeated-start/rate-limit
journal diagnostic, not continuing automatic attempts. Inspect manager Result,
ExecMainStatus/code, MainPID, local lifecycle status if available, and original
worker/state evidence. The exact 228 result spelling is captured in the lab,
not assumed from modern systemctl. After the root cause and actual old-worker
exit are established, an authorized operator may reset the failed/rate-limit
state and start the same reviewed unit. Waiting 300 seconds is not itself a
promise of automatic recovery. Never automate reset-failed/restart loops to
bypass the limit or exclusion. The [v228 rate-limit manual](https://github.com/systemd/systemd/blob/v228/man/systemd.service.xml)
also applies the limit to manual starts.

## Proposed candidate diff (not applied)

Against `scripts/bundle/file-mover.service.in`; all omitted lines, including
account placeholders, ExecStart, journal settings, KillMode, SendSIGKILL,
capabilities, NoNewPrivileges, UMask and installation target stay unchanged:

```diff
 [Service]
-Type=simple
+Type=notify
+NotifyAccess=main
+# Healthy full-state validation has no fixed startup duration.
+TimeoutStartSec=0
+# Proposed defaults; user decision and target qualification required.
+WatchdogSec=120
+RestartSec=5
+# v228 spellings and section placement.
+StartLimitInterval=300
+StartLimitBurst=3
+StartLimitAction=none
+# Suppress file cores; separately qualify piped-collector secret policy.
+LimitCORE=0
 ...
 # For the default 60-second mover budget. Set above your configured budget.
 TimeoutStopSec=75
-# Activation/retry remains explicit until the shipping policy is qualified.
-Restart=no
+# Preserve guard/worker refusal on every automatic attempt.
+Restart=on-failure
```

This is an illustrative diff; the `...` line is not literal unit syntax. Verify
the fully rendered unit with the **228** parser and reject unknown-directive
warnings. Existing isolation remains intact; do not enable PrivateTmp or other
mount/path changes as part of this slice. TLS/account/logging paths must retain
their existing provisioning and visibility. This is not the full SEC-014 hardening
backlog. No unit is installed, started or enabled by this design or an installer.

## Tests and acceptance plan

Use finite fake-clock tests where possible, then real disposable services.
No real host changes or new cgroup boundary are authorized here.

| Test | Required assertion |
|---|---|
| No manager environment | No notifier resources; exact current stdout/stderr bytes, including readiness, in logging-OFF mode. Internal/CLI helpers do not notify even if launched with inherited-looking environment. |
| Fake pathname and abstract sockets | Exact datagrams `READY=1\nSTATUS=Ready`, `WATCHDOG=1`, and the appropriate STOPPING bytes; no NUL/trailing newline, no secrets; bounded address/interval parsing and PID mismatch. |
| Ordering and failure | Pause each startup prerequisite; no READY before the final barrier. Pre-ready failure exits nonzero with no READY. Ready/stop races never send Ready after Stopping; repeated stop sends no new first-stop event or deadline. |
| Progress aggregation | Freeze each required loop individually, including one TLS executor while the other advances. Healthy unrelated probes/timer cannot produce pings. Idle loops acknowledge actual timed waits; frozen due-pass checkpoints cannot hide behind new producer progress. |
| Long work and faults | Copy/verify longer than 120 seconds with real supervised progress keeps heartbeats. An unresponsive coordinator supervision loop withholds them. A deliberately blocked child with a live supervisor is reported storage-degraded, not falsely declared complete or forcibly replaced. |
| SQLite and busy backoff | Finite BUSY recovery keeps legitimate progress; hold an owner call past freshness and prove stale status/withheld pings. No new authorizing read or command runs through ReadStore. |
| Notify sink failure | Full/unread datagram receiver, missing/unsafe address and error sends cannot block/fail transfer, fill unbounded memory or reset shutdown. A stuck sender owns no guard and respects its proposed drain budget. |
| Signal/watchdog interruption | Inject qualification-only pauses at claim, copy/verify and publication/receipt boundaries; preserve original state and file identities through abort/restart reconciliation. Never infer rollback from missing success. |

Coordinator target execution must use current **passed production and
nfs-qualification SLES gate artifacts**, with exact source/executable hashes.
Both debug/release modes and independent review remain required. Extend the
existing disposable [228 lifecycle fixture](SYSTEMD-LIFECYCLE-LAB.md); retain
manager version/RPM, unit text, parser diagnostics, notify receipts, Result and
PID/start identity, restart attempt times, exit/signal status, original state
identity and final cleanup report. Use shorter watchdog intervals only in named
lab cases with proportional freshness/cadence and explicit qualification labels;
retain at least one real-duration 120-second control.

Real-manager cases:

1. Slow guarded startup stays activating; READY changes manager state only after
   prerequisites. Invalid state/credentials/start failure never sends READY and
   produces a bounded restart/rate-limit sequence. Stop a paused pre-ready start
   by both signal and private operator control: no READY, unchanged first deadline,
   and no restart for prompt clean exit. Record the manager's pre-ready STOPPING
   behavior rather than assuming it matches Running shutdown.
2. Signal, private operator and error stops send STOPPING. Clean prompt exit 0
   does not restart; #134 fatal exit 1 restarts. Capture message ordering and
   unchanged first deadline. Manager-initiated stop remains stopped.
3. Inject a **qualification-only critical-loop hang**, not just slow payload I/O.
   Pings stop, 228 records watchdog failure/SIGABRT and attempts restart after the
   configured delay. No source/output corruption, ownership bypass or stale
   receipt acceptance is allowed. Do not equate timeout with refusal evidence.
4. Freeze a child while its supervisor is live; then stop. Prove incomplete
   shutdown and exclusion survive, including a restart contender. No automatic
   final SIGKILL or cleared epoch; restore only the owned fixture fault and wait
   for actual exit before recovery. Production NFS stays disabled; any real NFS
   variant needs its own approved disposable lab scope.
5. Repeated startup failure trips three-in-300-seconds policy; record actual
   manager diagnostics and no further automatic starts. Only the owned lab unit
   is reset after cause removal. Confirm longer-lived successful service does
   not accumulate starts outside the window.
6. Run sustained producer/status load and TLS/admin suites; legitimate load and
   long copies produce no false watchdog action. Compare notifier-off/on transfer
   measurements; hot-path probes allocate nothing and do no sink I/O. Any measurable
   regression needs review; this design does not invent a new performance allowance.

Fake sockets, host unit tests and a modern WSL manager are **development evidence**
only. The pinned 228-equivalent manager plus pinned SLES userspace can qualify
that exact lab profile, not the vendor SLES RPM/kernel or production deployment.
CI without a real 228 manager only proves datagram/application behavior. A green
ordinary SLES gate alone does not qualify manager notification or watchdog restart.
Failures, blocked setup and superseded packs remain retained without pass credit.

## Implementation sequence and documentation

After review and user approval, use small PRs, each locally tested by the coordinator:

1. Std notify transport, environment handling, ordered lifecycle Ready/Stopping
   integration and fake-socket/no-manager regressions. Do not enable watchdog in
   a candidate before its progress probes and tests exist.
2. Component-owned progress probes, supervisor wait coverage, aggregate evaluator
   and injected-hang/long-copy regressions. Preserve all existing API deadlines,
   custody semantics, writer action serialization and shutdown exclusion.
3. Candidate unit update and controlled 228 manager acceptance, including restart,
   rate limit and incomplete-stop cases, with both gate-mode artifacts. Update
   [operator guide](RUST-OPERATOR-GUIDE.md), [deployment matrix](SUPPORTED-DEPLOYMENT.md)
   and [offline install](OFFLINE-INSTALL.md) with actual results and limits.
   No host installation or enablement follows automatically.

Keep CTL-011 and CTL-012 Open until implementation and appropriately scoped
execution evidence are reviewed. D12 remains approved backlog; this design is
not requirement closure. Production NFS, full hardening, shipping and all FR
gate decisions remain separate.

## Decisions for the user (not yet approved)

| Decision | Recommendation | Trade-off / alternative |
|---|---|---|
| Default `WatchdogSec` | 120 seconds, heartbeat every 30 seconds, freshness 60 seconds. | Conservative control-loop slack; detection can approach 180 seconds from last progress. Shorter values need target/load evidence. |
| Watchdog enabled by default? | Yes **in the qualified future candidate**, only after all probes and target cases pass. Until then retain the current unit unchanged. | Earlier detection versus false abort risk on severe CPU/local-storage stalls; alternative is opt-in `WatchdogSec=0` by default. |
| `RestartSec` | 5 seconds. | Avoid rapid churn; recovery is delayed slightly. Delay never substitutes for worker exclusion. |
| Start-rate limits | Three starts in 300 seconds, `StartLimitAction=none`. | Persistent faults stop automatic recovery and need operator inspection; larger limits cause more churn. No reboot action. |
| Watchdog signal | Keep fixed v228 SIGABRT, `LimitCORE=0`, current control-group scope and `SendSIGKILL=no`. | Abrupt interruption requires original-state reconciliation. A configurable graceful watchdog signal requires a newer manager or separate design, not an unsupported directive. |
| Storage-stall scope | Monitor real coordinator/supervisor progress; classify a storage-blocked child with a live supervisor as degraded, not watchdog-dead. | Avoids false aborts of legitimate long I/O; does not detect every child-internal hang. A storage-completion deadline is separate scope and approval. |
| Startup timeout | Explicit `TimeoutStartSec=0`. | Healthy large-state validation can finish; blocked startup requires investigation rather than a fixed new timeout. Finite startup cutoff needs separate measurement/approval. |
| Auxiliary notifier drain | At most 250 ms total, within remaining shutdown time; sender owns no custody. | A stuck sender cannot block exit; final notification delivery is best effort. This is a new auxiliary cleanup budget, not a transfer/protocol timeout. |
| Abort/core privacy | Add `LimitCORE=0`; require a separately approved target dumpability/collector policy before activation. | File-core suppression alone does not stop a piped collector. No host security-policy changes are authorized by this design. |

No new crates or libsystemd linkage are proposed. Any newly required dependency,
protocol deadline, worker-adoption behavior, filesystem scope or host/cgroup
change is a separate user question; stop rather than silently expanding scope.
