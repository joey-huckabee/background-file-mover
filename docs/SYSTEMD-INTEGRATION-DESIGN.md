# Systemd integration: readiness, stopping, liveness and restart

Design only, requested by the user 2026-11-30 and independently approved at
`68fc55aa`. The coordinator assumes the recommendations under the user's
instruction to proceed while away; see the dated decisions below. Implementation
starts only after the coordinator confirms this design PR's merge. The user also
requires checking both 228 and modern systemd (2026-11-30). This addresses
approved backlog D12,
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

## Compatibility checked against both manager generations

The old-manager baseline is upstream **v228** plus the retained SLES-equivalent
lab. The modern source baseline is **v262**, matching the current published
manual version inspected 2026-11-30. Pin those tags for source review; a moving
`latest` manual is not a substitute for 228 documentation. Actual manager/RPM
versions and vendor backports must be recorded in both execution profiles.
This is not a claim that every intermediate or future version has been tested.

### Directives: all proposed and retained candidate settings

| Setting / placement | systemd 228 | Modern reference (v262) | Common candidate choice |
|---|---|---|---|
| [Unit] `Description` | Unit description. | Same role. | Retain. |
| [Service] `Type=notify` | READY completes notify startup. | Same; `notify-reload` is also available but not selected. | `notify`, with explicit final readiness barrier. |
| `NotifyAccess=main` | Accept the main process; alternatives include none/all. | Same main-process restriction; modern also supports exec and a runtime NOTIFYACCESS field. | Explicit main; no widening/override. |
| `WatchdogSec=120` | Enables manager watchdog after startup. | Same role; additional modern timeout/failure controls exist. | 120-second proposed profile, not a byte-throughput deadline. |
| `WatchdogSignal` | Unknown directive; abort signal is fixed SIGABRT. | Supported since 240; default SIGABRT, configurable. | Omit; require effective SIGABRT on both. |
| `Restart=on-failure` | Failure-based restart, not prompt clean exit. | Same selected policy. | on-failure; keep #134 exit accounting. |
| `RestartPreventExitStatus=0` | Supported since 189; suppress main-process exit 0 restarts. | Suppresses exit 0 restart even when pre-READY Result=protocol. | **User approved 2026-12-03, option B**; keep exit 1/watchdog restart behavior. |
| `RestartSec=5` | Fixed restart delay. | Same base delay; modern RestartSteps/RestartMaxDelaySec can add backoff if separately enabled. | 5 seconds; no modern restart/backoff overrides. |
| `StartLimitInterval=300`, `StartLimitBurst=3` in **[Service]** | Correct section and names. | Accepted compatibility entries mapped to unit rate limits in v262. | Keep this single common spelling/placement. |
| `StartLimitIntervalSec=300`, `StartLimitBurst=3` in **[Unit]** | Not the 228 spelling/placement. | Canonical newer form. Unit.StartLimitInterval also survives as a compatibility alias. | Document, do not mix into the common unit. |
| `StartLimitAction=none` | [Service]; no reboot/power action on limit. | Canonical [Unit], with [Service] compatibility alias. | Retain [Service] alias and none. |
| `TimeoutStartSec=0` | Disables startup timer. | Zero is accepted as infinity by the timeout parser; modern documentation prefers infinity. | Keep 0, verify effective infinite start budget. |
| `TimeoutStopSec=75` | Manager stop wait; existing kill policy governs escalation. | Manager stop wait; extension messages and modern TimeoutStopFailureMode can alter behavior. | 75 only for app budget 60; no extension or failure-mode override. |
| `TimeoutAbortSec`, `TimeoutStopFailureMode`, `FinalKillSignal` | Not part of this 228 candidate; do not introduce newer controls. | Separate abort wait/failure modes/final signal can affect teardown. | Omit; inspect effective modern values, never assume identical abort timing. |
| `KillMode=control-group` | Unit-scoped termination/abort includes its cgroup. | Same scope; safer restart refusal with surviving cgroup members is documented with SendSIGKILL=no. | Retain; app guard remains authoritative on both. |
| `SendSIGKILL=no` | Skip final SIGKILL escalation; not the initial watchdog SIGABRT. | Skip final kill; control-group/mixed units with old processes are not restarted. | Retain; no worker-adoption or kill workaround. |
| `LimitCORE=0` | File-core size limit; not protection against every piped collector. | Same caveat. | Proposed limit; separate target core-privacy decision remains. |
| `StandardError=journal`, `SyslogLevelPrefix=yes` | Journal stderr with recognized priority prefixes. | Same selected behavior. | Retain existing logging policy. |
| `User`, `Group`, `ExecStart` | Configured service identity and executable/argv. | Same selected behavior. | Retain resolved placeholders; no shell/helper notifier. |
| `CapabilityBoundingSet=` (empty), `NoNewPrivileges=yes`, `UMask=0077` | Existing confinement and private creation mask. | Same selected intent. | Retain, no new capabilities or writable paths. |
| [Install] `WantedBy=multi-user.target` | Installation linkage when an administrator enables it. | Same role. | Retain; design does not authorize enablement. |

**Legacy names and warnings:** the pinned v262 parser explicitly retains
Service.StartLimitInterval, Service.StartLimitBurst and Service.StartLimitAction
as compatibility entries, using ordinary parsers rather than an obsolete-setting
warning callback. Thus these are not unknown/ignored settings, and no
alias-specific warning is expected from that stock parser. Do not assert this
for every distribution or intermediate version. Capture all target verify/load
warnings and effective values; a vendor warning/removal requires review. The
hybrid `[Service] StartLimitIntervalSec=` is not the chosen alias. See the
[v262 parser](https://github.com/systemd/systemd/blob/v262/src/core/load-fragment-gperf.gperf.in)
and [parser callbacks](https://github.com/systemd/systemd/blob/v262/src/core/load-fragment.c).

The canonical modern rate-limit form is documented in the
[v262 unit manual](https://github.com/systemd/systemd/blob/v262/man/systemd.unit.xml).
The [228 parser](https://github.com/systemd/systemd/blob/v228/src/core/load-fragment-gperf.gperf.m4)
is the authority for old section/name support. Do not emit both forms and rely
on unknown-key warnings or assignment order to choose the effective policy.

### Notify transport and fields

| Feature | systemd 228 | Modern reference (v262) | Application policy on both |
|---|---|---|---|
| NOTIFY_SOCKET pathname `/...` or abstract `@...` | Both Unix datagram forms work; @ maps to a leading NUL address byte. | Both remain supported. | Support both; never create/unlink endpoint or log its value. No new non-Unix transport. |
| NOTIFY_SOCKET unset | No manager notification. | Same no-op contract. | No notifier/resources or output change. |
| WATCHDOG_USEC / optional WATCHDOG_PID environment | Negotiated interval and optional matching-process check. | Same check. | Checked parse; only daemon PID may feed; strip from children. |
| `READY=1` | Completes Type=notify startup. | Same; not a general progress indication. | Send only for the real Ready transition. |
| `STATUS=...` | Supported human status text (confirmed in 228 code). | Supported human status text. | Fixed secret-safe single lines only. |
| `STOPPING=1` | Records stop; a running service enters stop state. A pre-ready start does not get that transition merely from the tag. | Also records stop; since 259 it is final: later READY/RELOADING is rejected. Pre-ready state still needs explicit testing. | One-way stop on both; never READY-after-STOPPING. |
| `WATCHDOG=1` | Refreshes watchdog timestamp. | Same heartbeat. | Only after actual component-progress validation. |
| `MAINPID=...` | Can announce main PID subject to manager checks. | Same concept, with additional modern pidfd-based forms. | **Do not send**: ExecStart is already the main daemon; no PID adoption/reparenting. |
| `RELOADING=1`, then `READY=1` | Reload notification pair exists. | Exists; Type=notify-reload adds a manager-synchronized reload protocol. | **Do not send**. Existing private TLS reload is not a general systemd config reload; no ExecReload/notify-reload added. |
| `MONOTONIC_USEC=...` | Not interpreted by 228. | Available since 253; monotonic microseconds synchronize notify-reload cycles. | Not sent; internal monotonic clocks remain local. |
| `WATCHDOG=trigger` | Not recognized as a watchdog action; only literal WATCHDOG=1 refreshes it. | Available since 243; can trigger watchdog action even if WatchdogSec is off. | Never send; deliberate fault tests withhold pings. |
| Runtime notification `WATCHDOG_USEC=...` | Not supported as a runtime interval change. | Can change watchdog interval (since 233). | Never send; do not change the negotiated policy. Distinct from the environment variable. |
| `EXTEND_TIMEOUT_USEC=...` | Not supported. | Since 236, can extend eligible startup/runtime/stop waits; first message must arrive before expiry and renewal must continue. | Never send: do not bypass either manager budget or original application deadline. |
| `ExtendTimeoutUsec` / `ExtendTimeoutUsec=` | No unit directive by this name. | No unit directive by this name; actual notify field is EXTEND_TIMEOUT_USEC. | Do not configure a fictitious directive/API. |
| Notification barrier, runtime NOTIFYACCESS, modern pidfd fields | Not this 228 protocol. | Additional synchronization/access/identity features exist. | No barrier or runtime access/PID manipulation in the common implementation. |

Field references: [228 notification manual](https://github.com/systemd/systemd/blob/v228/man/sd_notify.xml)
and [228 receive code](https://github.com/systemd/systemd/blob/v228/src/core/service.c);
[v262 notification manual](https://github.com/systemd/systemd/blob/v262/man/sd_notify.xml)
and [v262 receive code](https://github.com/systemd/systemd/blob/v262/src/core/service.c).
Transport/environment references: [228 sd-daemon](https://github.com/systemd/systemd/blob/v228/src/libsystemd/sd-daemon/sd-daemon.c),
[v262 sd-daemon](https://github.com/systemd/systemd/blob/v262/src/libsystemd/sd-daemon/sd-daemon.c),
and [v262 watchdog environment](https://github.com/systemd/systemd/blob/v262/man/sd_watchdog_enabled.xml).

**Selected strategy: one common unit and one common notification subset**, not
version-detected binary behavior or two units. Retain the accepted 228 rate-limit
spellings in [Service]; the checked modern parser accepts them. Use only READY,
STATUS, STOPPING and conditional WATCHDOG=1, with no extensions. Omit WatchdogSignal
so both defaults remain SIGABRT. The modern canonical spelling is explanatory,
not a second shipping variant. Qualify the same rendered unit on both managers;
if an actual target no longer accepts these aliases, return for review of explicit
per-version templates rather than silently dropping rate limiting.

Other versioned references: [228 service manual](https://github.com/systemd/systemd/blob/v228/man/systemd.service.xml),
[v262 service manual](https://github.com/systemd/systemd/blob/v262/man/systemd.service.xml),
[228 kill manual](https://github.com/systemd/systemd/blob/v228/man/systemd.kill.xml),
and [v262 kill manual](https://github.com/systemd/systemd/blob/v262/man/systemd.kill.xml).

## Readiness and startup failure

The daemon captures notification environment only for a normal service run,
before creating its threads. Account/status/stop/inspection/transfer/internal
worker commands never start a notifier. `NOTIFY_SOCKET` unset means a no-op:
no notifier thread/socket, no progress registry work, and today's exact console
stdout readiness and stderr bytes remain unchanged on the normal readiness path.
Exception, including without a manager: a stop ordered before readiness skips
the `Ready on …` line and the `service_ready` event; a stopping service must not
announce readiness. Enabling integration is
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
Modern v262 also disarms its service watchdog when entering stop; see its
[service state transitions](https://github.com/systemd/systemd/blob/v262/src/core/service.c). It additionally refuses reversing STOPPING with READY/RELOADING;
our one-way phase ordering must work on both, without relying on that newer check.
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
The 120-second profile is the coordinator's assumed answer recorded below,
not a measurement or a new producer/read/TLS operation deadline.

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
  slow storage by a time threshold alone. This scope is an assumed decision below,
  subject to user revision.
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
This auxiliary-thread drain policy is an assumed decision below, subject to user
revision. No notification barrier or manager acknowledgement is invented.

## Restart and custody

Recommend `Restart=on-failure`, `RestartSec=5`, three starts per 300 seconds.
These are manager policy settings, not producer retry delays or a new service
operation timeout. Prompt clean operator/signal stop exits 0 and does not
restart; #134 error stop exits 1 and is eligible; watchdog failure is eligible.
An explicit manager stop suppresses automatic restart. Timeouts and fatal
signals are failures, not clean exits. See the v228
[restart policy](https://github.com/systemd/systemd/blob/v228/man/systemd.service.xml).

Keep the v228 watchdog's **SIGABRT**. Modern v262 permits selecting another
WatchdogSignal, but the common unit deliberately omits it and keeps SIGABRT.
Do not propose `WatchdogSignal=SIGTERM` for a unit that must run on 228. With
`KillMode=control-group`, abort can affect the
unit's other processes too; do not assume only the main PID dies. Keep
`SendSIGKILL=no`: it disables final SIGKILL escalation, not the initial watchdog
abort. Propose `LimitCORE=0` to suppress ordinary file core dumps, without
changing the abort failure result. It is **not** a complete secret-exclusion
policy: Linux can ignore that limit for a piped core collector (see the
[kernel coredump path](https://github.com/torvalds/linux/blob/v4.4/fs/coredump.c)).
Before enabling the watchdog on a real target, separately approve and qualify
its dumpability/collector policy so an abort cannot export credential memory.
No host-wide collector or sysctl change is authorized here. Validate signal/result
behavior on both the actual 228-equivalent and modern lab managers and later the
vendor targets. Modern abort timing may use TimeoutAbortSec/manager defaults;
record those separately from TimeoutStopSec, without changing the application
shutdown deadline or sending timeout extensions. Versioned [kill semantics](https://github.com/systemd/systemd/blob/v228/man/systemd.kill.xml)
and [abort/cgroup implementation](https://github.com/systemd/systemd/blob/v228/src/core/unit.c)
are the basis; no signal handler attempts recovery, database writes or source deletion.

After abort, retain original state, receipts, WAL and files. Source claims,
allocation/publication uncertainty and missing receipts reconcile on a normal
same-state startup, or refuse safely. A TCP close/manager failure is not rollback
or cancellation proof. Confirmed 202 replay still requires custody validation.

A restart delay is **not** proof that all old processes or I/O have exited.
The retained 228 profile may attempt a new ExecStart while old children remain.
Modern control-group behavior with SendSIGKILL=no can instead refuse the restart
while old cgroup processes exist; this stronger manager behavior is not an app
exclusion guarantee. Every contender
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

## Proposed common candidate diff (not applied)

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
+# Assumed defaults (2026-11-30); target qualification required.
+WatchdogSec=120
+RestartSec=5
+# v228 form; also accepted by the checked modern compatibility parser.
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
+# User-approved2026-12-03: exit 0 must not relaunch a pre-READY notify service.
+RestartPreventExitStatus=0
```

This is an illustrative diff; the `...` line is not literal unit syntax. Verify
the same fully rendered unit with **both 228 and modern parsers**, retain all
warnings, and reject unknown/ignored directives. Confirm effective rate limits,
restart delay, notify access, watchdog/signal, stop/abort budgets and kill policy;
parsing without an error is not proof a setting took effect. Existing isolation
remains intact; do not enable PrivateTmp or other
mount/path changes as part of this slice. TLS/account/logging paths must retain
their existing provisioning and visibility. This is not the full SEC-014 hardening
backlog. No unit is installed, started or enabled by this design or an installer.

## Tests and acceptance plan

Both manager generations are mandatory: the pinned 228-equivalent SLES-userland
lab **and a pinned modern real-systemd run**. Record its actual release/package,
image and effective configuration. Target v262 for the new modern lab profile,
or a newer release rechecked before execution. An older modern WSL manager can
provide additional development coverage, but does not prove v262 or the
since-259 STOPPING semantics. A modern lab qualification needs a retained
versioned fixture/report and exact gate artifacts.
One version's pass cannot substitute for the other's. No manager run was made
for this docs update.

Use finite fake-clock tests where possible, then real disposable services.
No real host changes or new cgroup boundary are authorized here.

| Test | Required assertion |
|---|---|
| No manager environment | No notifier resources; exact current stdout/stderr bytes on normal readiness in logging-OFF mode; a stop before readiness skips Ready/service_ready. Internal/CLI helpers do not notify even if launched with inherited-looking environment. |
| Parser/compatibility | Render the identical common unit for both managers. Prove the legacy [Service] rate-limit entries set interval=300/burst=3/action=none on modern as well as 228; capture alias/deprecation/unknown-key warnings. A separate modern-only canonical [Unit] fixture must produce the same effective limits. Do not deploy the intentionally incompatible hybrid [Service] StartLimitIntervalSec. |
| Fake pathname and abstract sockets | Exact datagrams `READY=1\nSTATUS=Ready`, `WATCHDOG=1`, and the appropriate STOPPING bytes; no NUL/trailing newline, no secrets; bounded address/interval parsing and PID mismatch. |
| Wire subset / newer features | Capture every emitted datagram on both profiles: only approved READY/STATUS/STOPPING/WATCHDOG=1 fields. No MAINPID, RELOADING, MONOTONIC_USEC, WATCHDOG=trigger, runtime WATCHDOG_USEC, EXTEND_TIMEOUT_USEC, access override or barrier. Private TLS reload changes no systemd reload protocol or application shutdown deadline. |
| Ordering and failure | Pause each startup prerequisite; no READY before the final barrier. Pre-ready failure exits nonzero with no READY. Ready/stop races never send Ready after Stopping; repeated stop sends no new first-stop event or deadline. |
| Progress aggregation | Freeze each required loop individually, including one TLS executor while the other advances. Healthy unrelated probes/timer cannot produce pings. Idle loops acknowledge actual timed waits; frozen due-pass checkpoints cannot hide behind new producer progress. |
| Long work and faults | Copy/verify longer than 120 seconds with real supervised progress keeps heartbeats. An unresponsive coordinator supervision loop withholds them. A deliberately blocked child with a live supervisor is reported storage-degraded, not falsely declared complete or forcibly replaced. |
| SQLite and busy backoff | Finite BUSY recovery keeps legitimate progress; hold an owner call past freshness and prove stale status/withheld pings. No new authorizing read or command runs through ReadStore. |
| Notify sink failure | Full/unread datagram receiver, missing/unsafe address and error sends cannot block/fail transfer, fill unbounded memory or reset shutdown. A stuck sender owns no guard and respects its proposed drain budget. |
| Signal/watchdog interruption | Inject qualification-only pauses at claim, copy/verify and publication/receipt boundaries; preserve original state and file identities through abort/restart reconciliation. Never infer rollback from missing success. |

### Mandatory large-history acceptance gate

Name the dataset **SD-WD-HISTORY-10K256**: **10,000 retained jobs, each with 256
files: 2,560,000 file rows and 2,560,000 completed claim rows**. Reuse the synthetic
row/identity shape of
[`read_startup_at_ten_thousand_jobs_does_not_repeat_content_validation`](../rust/crates/mover-store/src/tests.rs)
and the [read-pool qualification bound](DATABASE-READ-POOL-DESIGN.md#planned-tests-and-measurements).
Prepare valid settled-Cancelled records for all jobs offline, so they are eligible
for online history clear without payload effects or active workers. This is a
synthetic database, not 2,560,000 physical payload files. Preserve a validated
pre-clear copy for repeatable startup and online runs.

Run both phases on **228 and the modern manager**, with the planned watchdog
candidate and actual progress instrumentation:

1. **Startup validation on the full dataset:** require successful guarded writer
   validation, reader startup and the final readiness barrier on the pre-clear
   state. Record full-validation and reader-open durations. No READY may precede
   validation; a corrupted-final-job control must fail without READY. Startup
   watchdog monitoring is not active before READY, so this adds no sixty-second
   total-startup limit or replacement for TimeoutStartSec=0.
2. **Online history clear:** while Running, clear all 10,000 settled-Cancelled
   jobs through the existing online admin action/writer path, using its existing
   selection/batch limits. No offline clear, VACUUM, direct competing writer or
   relaxed authorization bypass may substitute. Require the completed clear
   results to account for all 10,000 jobs and final retained job/file counts to
   be zero. Throughout the online operation, record actual writer command/idle
   checkpoints and their maximum gap: **every gap must stay below the 60-second
   freshness window**, including with queued display polling. Require continuing
   valid heartbeats and **no watchdog abort**. Merely finishing before manager
   expiry or observing no abort while the watchdog was disarmed is not a pass.

**Both phases must pass before enabling the watchdog in any candidate.** A
missed writer-freshness window, abort, unexpected skipped clear or unsuccessful
operation blocks enablement; investigate and obtain separate approval for any
needed product change. Do not increase the window or fake progress to pass.
`max_retained_jobs` has no finite product upper bound: 10,000/2,560,000 is the
existing stated **qualification bound**, not a new supported maximum. Larger
histories remain allowed; qualify the larger intended deployment workload before
claiming that its watchdog profile is safe. The existing ignored scale test alone
does not prove this new online-clear/watchdog acceptance case.

Coordinator target execution must use current **passed production and
nfs-qualification SLES gate artifacts**, with exact source/executable hashes.
Both debug/release modes and independent review remain required. Extend the
existing disposable [228 lifecycle fixture](SYSTEMD-LIFECYCLE-LAB.md), and use
an independently pinned modern manager fixture with the same rendered unit,
application artifacts and local custody layout. Retain
manager version/RPM, unit text, parser diagnostics, notify receipts, Result and
PID/start identity, restart attempt times, exit/signal status, original state
identity and final cleanup report. Use shorter watchdog intervals only in named
lab cases with proportional freshness/cadence and explicit qualification labels;
retain at least one real-duration 120-second control.

Run these real-manager cases on **both** versions; record differences instead
of asserting identical manager result strings or teardown timing:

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
   Pings stop, each manager records watchdog failure with effective SIGABRT and
   follows its restart/old-cgroup policy. Check RestartSec=5 against actual
   restart-eligible time, not against the instant the hang was injected. No source/output corruption, ownership bypass or stale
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

Fake sockets/host unit tests and an unpinned modern WSL exercise are
**development evidence**, not qualification. A retained modern pinned-manager
fixture/report qualifies only that modern lab profile; it is not 228 evidence.
The pinned 228-equivalent manager plus pinned SLES userspace qualifies only that
old-manager lab profile, not the vendor SLES RPM/kernel or production deployment.
CI needs both real-manager profiles for this acceptance; application-only SLES
CI cannot prove manager notification/watchdog/restart on either. Failures,
blocked setup and superseded packs remain retained without pass credit.

## Implementation sequence and documentation

After the coordinator confirms the reviewed design's merge, use small PRs under
the assumed decisions below, each locally tested by the coordinator:

1. Std notify transport, environment handling, ordered lifecycle Ready/Stopping
   integration and fake-socket/no-manager regressions. **No watchdog and no unit
   changes in PR 1.** Preserve exact no-manager console readiness. Do not enable
   watchdog in a candidate before its progress probes and tests exist.
2. Component-owned progress probes, supervisor wait coverage, aggregate evaluator
   and injected-hang/long-copy regressions. Preserve all existing API deadlines,
   custody semantics, writer action serialization and shutdown exclusion.
3. Common candidate unit update and controlled **228 plus modern** manager
   acceptance, including restart, rate limit and incomplete-stop cases, with both
   gate-mode artifacts and effective-setting/warning capture. Update
   [operator guide](RUST-OPERATOR-GUIDE.md), [deployment matrix](SUPPORTED-DEPLOYMENT.md)
   and [offline install](OFFLINE-INSTALL.md) with actual results and limits.
   No host installation or enablement follows automatically.

Keep CTL-011 and CTL-012 Open until implementation and appropriately scoped
execution evidence are reviewed. D12 remains approved backlog; this design is
not requirement closure. Production NFS, full hardening, shipping and all FR
gate decisions remain separate.

## PR 2 implementation notes (2026-11-30; execution pending)

The progress watchdog is implemented in the executable, with **no unit change**
and no candidate watchdog enablement. It is active only when the daemon captured
a valid NOTIFY_SOCKET plus a matching WATCHDOG_USEC/WATCHDOG_PID profile. The
120-second manager interval derives 30-second heartbeats and 60-second freshness;
other positive negotiated intervals derive the same quarter/half ratios. Timed
notifier parks have a one-millisecond scheduling floor to bound auxiliary wake
frequency; this is not a promise that arbitrarily short manager intervals are
supportable. Invalid values receive the generic diagnostic and no invented
heartbeat policy. No runtime interval update is sent or accepted.

`mover-store::liveness` separates non-cloneable owner capabilities from read-only
probes. Required keys are fixed from the validated configuration, sealed before
READY and never retired to conceal a missing thread. Claim, delivery, writer,
observation, each reader, control, enabled source-space, reactor and both enabled
TLS executor loops advance only their own capabilities. The claim thread also
has a separately gated timer-scheduling witness: progress of one active producer
may refresh it only after the real due-pass boundary was checked/executed.
Missing, stale or exited components withhold feeding; the evaluator never sends
STOPPING simply because a probe is stale (that would disarm the manager before
watchdog expiry).

The actual payload exchange/reap, bootstrap supervision and delivery receipt
polls publish supervisor progress, including while child completion is absent.
A supervisor still polling a child after the freshness interval produces fixed
STATUS text `Supervised operation pending; supervisor live` and remains eligible
to feed. This intentionally does not distinguish an internal child hang from
arbitrarily slow storage. A blocked Store command receives no such exemption.
Writer and observation idle receivers use timed waits only when tracked; the
writer's SQL, actions, callbacks, retry semantics and serialization do not move.

The auxiliary notifier now parks, awakened by lifecycle publishers and its
heartbeat/evaluation or failed-send retry deadlines. It performs no lifetime
10-ms polling. STOPPING has priority over pending status/heartbeat messages;
health and phase are checked again before sending a ping. The original 250-ms
total drain and original shutdown deadline remain. Intermediate startup cleanup
can set stop without publishing a clean STOPPING: the startup error is recorded
before the first failure notification. The failed-startup regression now requires
exactly one `STOPPING=1\nSTATUS=Stopping after service failure` datagram and no READY.

New unit tests cover environment parsing, independent required probes, missing
registration, owner exit, timer-witness gating, clock expiry and real fake-socket
heartbeat suppression/recovery/order. Qualification-only API regressions drive
the real service with an 8-second fake-manager profile (2-second heartbeat,
4-second freshness), arm claim/writer pauses only after a positive heartbeat,
require silence after stale STATUS, then release and require recovery. A copy
child paused for ten seconds must keep feeding and report degraded supervision,
then finish and commit after release. Cleanup releases owned rendezvous faults
and joins the request before stopping the owned fixture. Production builds skip
these fault cases explicitly; they contain no injected-hang path.

**Execution reported by the coordinator/reviewer at `3e21a6b`:** CI was fully
green; all three original `systemd_watchdog` API tests actually ran and passed
in debug and release nfs-qualification artifacts (not skipped). These cover the
claim/writer faults and single-file supervised copy, not parallel-file waiting.
The reviewer found the parallel supervisor gap and untracked reap overhead below;
new follow-up regressions still await coordinator execution. The cloud worker has
not run Cargo/fmt/Clippy, Rust/API/TLS suites or the load comparison. Shortened fake-manager tests are development evidence only,
not systemd qualification or a real NFS-stall experiment. PR 3 still requires both
real systemd 228 and modern-manager profiles, long-history validation/online clear
on 10,000 jobs × 256 files (2,560,000 file/claim rows), original-state watchdog
abort/restart reconciliation, rate limits, core-privacy approval and all other
acceptance cases before any candidate enablement.

### PR 2 review follow-up: parallel supervision and fast untracked reaping

When `delivery_file_concurrency > 1`, the delivery coordinator owns the progress
capability; scoped file threads own their individual sessions. The parent now
polls actual scoped-thread completion under a supervision scope, refreshing its
own witness, instead of blocking silently in the all-files join. No capability
is copied to file threads. The original scope still joins every file thread and
its child before the manifest barrier, propagates panics and retains custody.
Untracked parents keep their original blocking scope join. Tracked completion
polls start at 1/2/5/10 ms and back off to at most 100 ms.

The added parallel-copy regression sets file concurrency to two and submits two
files: one nonempty file paused at copy_chunk and one empty sibling, which cannot
hit that pause. It requires the sibling to publish while the first stays paused,
then ten seconds of healthy/degraded watchdog feeding, release and final commit.
This exercises the actual scoped-thread join and fails with the original silent
parent wait; it does not rely on two children racing for one exclusive marker.

Child reaping likewise preserves the original blocking kill/wait on an untracked
thread, even if another thread has a progress registry. Tracked reaping uses the
short backoff above while retaining the assignment through actual exit. A new
unit regression handshakes with nine owned `/bin/cat` children before measuring
kill/reap latency, reports the median and samples (expected about 1 ms when idle)
and rejects a median of 50 ms or more, allowing scheduling slack while catching
the old fixed 100-ms sleep. This measurement has not run in the cloud; no measured
latency is claimed. Reaping errors still never authorize custody release.

Unused `watchdog_reactor` and `watchdog_delivery_loop` qualification pause points
are removed. Their owner progress probes remain; the tested claim/writer faults
and existing child copy pause remain. No candidate unit, API deadline, action
serialization or shutdown-exclusion policy changes in this follow-up.

## PR 3 submitted: common unit and real-manager harness (results pending)

The common candidate now contains the specified notify/watchdog/restart policy;
it is **not qualified for installation or activation**. Both pinned profile
matrices, history acceptance, evidence review and separately approved target
core privacy remain prerequisites. The user's 2026-12-01 collector approval is
limited to the disposable Podman lab VM, with explicit pattern checking and
post-abort metadata-only verification; it grants no target approval. Run commands, exact new Fedora image base,
package/image-freeze policy, case overrides, limits and pending result tables
are in [the extended lifecycle lab](SYSTEMD-LIFECYCLE-LAB.md#14-notifywatchdogrestart-candidate-acceptance-pr-3-results-pending).
The 228 bootstrap helpers are reused unchanged; no broader host-cgroup authority
or real host unit/sysctl change is introduced. Ordinary SLES CI and unpinned WSL
manager runs do not substitute for either pinned profile.

The history harness measures successful fresh writer-side confirmation/clear
request intervals and computes a **conservative upper bound** on writer probe
checkpoint gaps, rather than claiming unexposed exact internal timestamps.
The writer pulses at command dispatch entry; every such successful request
therefore encloses an actual checkpoint. Consecutive serial intervals bound the
inter-checkpoint gap by end(next)-start(previous). Confirmations bracket all
online clear work, and every bound must stay below 60 seconds, with display
polling, continuing watchdog receipts, no stale status and exact cleared counts.
This proves the required freshness inequality without runtime telemetry or a
new Store path; the lab records the full method and intervals for review.
Startup writer validation plus reader readiness is externally timed together;
no unmeasured per-phase breakdown is reported.

**Parallel-delivery limitation:** a scoped file thread hung in non-child work
can remain degraded while the parent supervisor polls its exit. This is not
proof that every file-thread logic hang is detected; separate writer and other
critical-loop freshness still apply. The four PR 2 watchdog API regressions
are confirmed executed in debug/release nfs-qualification artifacts; they are
not real-manager acceptance. CTL-011 and CTL-012 stay Open.

### PR 3 review blockers (unapproved; 2026-12-01)

The harness adds action/PID-scoped receipts, live-notifier critical-loop hangs,
claim/copy/pre-publication interruption, restart-delay measurements, frozen-child
stop/contender observation, real new-transfer pressure, off/on fixed work and the
long-lived start-window check. It also adds an independently armed qualification reactor pause for live-notifier
watchdog tests at the claim/copy/publication boundaries, a qualification-only pause after
publication but before its receipt, with a real-manager reconciliation case, and
opt-in fixed secret-safe startup diagnostics separately measuring full writer
validation and reader-pool opening. These small Rust additions require fresh
SLES gates; old cd18a95 gates cannot qualify them. No normal non-lab output or
runtime effect/custody/deadline policy changes.

Full TLS/admin suites under managed fixture lifecycles still need the missing
adapter identified in lab §14. This remains an explicit unapproved gap and blocks
PASSED; history HTTPS and transfer load are not substituted for those suites.
No requirement or acceptance criterion is waived by this documentation.

The exact lab collector decision is SD-LAB-CORE-20261201 (user, 2026-12-01), with
its whole-pattern hash and fixed rootful VM connection recorded in lab §14. Both
manager fixtures share the VM collector. The kernel still sends a pipe helper
the core stream despite RLIMIT_CORE=0; `%c=0` and observed Storage:none address
storage, not journal metadata exposure. Synthetic environment/cmdline/maps and
other metadata may remain in the VM journal under this approval; no production
target policy is approved. The image built against live Rawhide repositories
cannot be reproduced identically from the Containerfile alone; only its frozen
image ID and recorded package NEVRAs identify the observed manager profile.

### WSL collector observability blocker (2026-12-01)

The first WSL root entry view has init, not systemd, as PID 1 and cannot reach
journald/coredump records. The read-only namespace/report probe and explicit
non-container VM manager namespace selection are documented in lab §14. No
collector is assumed observable merely from an empty record set or a functioning
lab manager's journal. Armed and confirmed core-termination states are now
separate; only proven non-core terminal exits bypass a coredump query. Actual or
unknown core outcomes retain the strict Storage:none rule. If the VM has no
observable collector backend, accepting that limitation or a different proof
method is a new user decision, **not approved by the existing collector flag**.
No sysctl/config/ACL change, target-policy approval or qualification is inferred.

The returned read-only probe now confirms the VM backend: WSL-entry PID 17 is
root systemd PID 1 in its own namespace, with active journald/coredump socket;
the lab managers are distinct excluded containers. Both retained processes did
terminate with SIGABRT. Queries now explicitly enter the reviewed VM namespace
and resolve each collector PID through a unique public boot/time/owned-cgroup/
NSpid identity record before requiring Storage:none. Reachability alone is not
storage qualification. Missing or ambiguous identity/storage remains blocked;
this is an observer correction, not a privacy-policy waiver. See lab §14 for the
cleanup command and recorded distinctions between all three PID views.

### SD-LAB-CORE-20261201: kernel diagnostics declined (user, 2026-12-01)

The user did **not** accept kernel `pipe failed` lines as a second no-core
proof. The earlier draft amendment is withdrawn. Such lines may be collected
only as **diagnostic only; not an accepted no-core proof (user declined
2026-12-01)**. They cannot pass acceptance or strict cleanup. A missing collector
Storage:none record remains unverifiable and fails closed on this VM.

`core_pattern` belongs to the **shared WSL2 kernel**. The suggestion that crashes
in other WSL distributions also produce no cores is the reviewer's **unverified
inference**, not a measured guarantee. Read-only inspection uses the Windows
WSL entry path and nsenter into the discovered non-container systemd namespace;
the harness never changes sysctls, collector settings or host configuration.

### Partial WSL matrix (user, 2026-12-01)

`--exclude-watchdog-abort` omits every deliberate watchdog/SIGABRT case, recording
each as not_run: **user decision 2026-12-01: crash collector unverifiable on shared
WSL2 kernel; deferred to non-WSL target**. It requires no core-approval token,
records that no abort was armed, and cannot report PASSED. Successful remaining
cases yield **PARTIAL: watchdog abort unqualified**; ordinary failures still fail.
All other tests retain their assertions. Watchdog operation is **NOT qualified**.
The intended official qualification environment is a forthcoming **non-WSL AWS
EC2 instance**; no AWS-specific integration is introduced here. Abort cases and
all other coverage gaps must pass/review there before qualification; this partial
matrix does not authorize deployment or watchdog activation on a real host.

### Explicit legacy fixture retirement (2026-12-01)

The user authorizes a separate `--cleanup REPORT --retire-pre-snapshot` path for
known published pre-snapshot failed reports without any arm-time roster field.
It rechecks the owned container/image/nonce and unchanged approved pattern/boot,
every SIGABRT PID/comm reported in the old manager journal against exact unique
kernel pipe-failure lines, no collector records since that report's timestamp,
and no core files in either VM view. It checkpoints a new cleanup ledger before
normal owned 228 teardown; the original report stays failed and untouched.
The result is explicitly **pre-snapshot fixture retired; NOT acceptance evidence;
arm-time roster unavailable**. Unknown/post-feature sources, any roster field,
identity mismatch or unverified remaining evidence refuse. This is historical
resource housekeeping, not a new acceptance proof, a waiver for current runs or
observed target core-privacy policy. See lab §14 for the command and complete
record/checkpoint behavior; shared WSL2 sysctls remain unchanged.

## Decisions (assumed 2026-11-30; user may revise)

Assumed by the coordinator under the user's 2026-11-30 instruction to proceed
while away with the recommendations; user confirmation pending.

Each answer below adopts the stated recommendation. This is not separate approval
of a real target's core-privacy policy, host installation or activation. The user
may revise the assumptions later.

| Decision | Recommendation / assumed answer | Trade-off / alternative |
|---|---|---|
| Default `WatchdogSec` | **Assumed answer:** 120 seconds, heartbeat every 30 seconds, freshness 60 seconds. | Conservative control-loop slack; detection can approach 180 seconds from last progress. Shorter values need target/load evidence. |
| Watchdog enabled by default? | **Assumed answer:** Yes **in the qualified future candidate**, only after all probes and target cases pass. Until then retain installed/active units unchanged; the unqualified candidate template configures the profile for PR 3 acceptance only. | Earlier detection versus false abort risk on severe CPU/local-storage stalls; alternative is opt-in `WatchdogSec=0` by default. |
| `RestartSec` | **Assumed answer:** 5 seconds. | Avoid rapid churn; recovery is delayed slightly. Delay never substitutes for worker exclusion. |
| Start-rate limits | **Assumed answer:** Three starts in 300 seconds, `StartLimitAction=none`. | Persistent faults stop automatic recovery and need operator inspection; larger limits cause more churn. No reboot action. |
| Watchdog signal | **Assumed answer:** Keep v228's fixed and modern's default SIGABRT by omitting WatchdogSignal; `LimitCORE=0`, current control-group scope and `SendSIGKILL=no`. | Modern can configure it, but doing so breaks this common 228 unit; a different signal requires a separate policy/template decision. Abrupt interruption requires original-state reconciliation. |
| Kill mode | **Assumed answer:** Keep `KillMode=control-group` with `SendSIGKILL=no`. | Retains the current qualified kill-mode policy. Watchdog abort can reach workers mid-effect, so new abort/reconciliation cases must pass before enablement. Modern systemd refuses restart while old unit processes remain; application custody exclusion is mandatory on both versions. `KillMode=mixed` plus `SendSIGKILL=no` would abort only the coordinator, allowing workers to finish their step (not guaranteeing blocked I/O returns); it is a future option needing separate evidence. |
| Storage-stall scope | **Assumed answer:** Monitor real coordinator/supervisor progress; classify a storage-blocked child with a live supervisor as degraded, not watchdog-dead. | Avoids false aborts of legitimate long I/O; does not detect every child-internal hang. A storage-completion deadline is separate scope and approval. |
| Startup timeout | **Assumed answer:** Explicit `TimeoutStartSec=0`. | Healthy large-state validation can finish; blocked startup requires investigation rather than a fixed new timeout. Finite startup cutoff needs separate measurement/approval. |
| Auxiliary notifier drain | **Assumed answer:** At most 250 ms total, within remaining shutdown time; sender owns no custody. | A stuck sender cannot block exit; final notification delivery is best effort. This is a new auxiliary cleanup budget, not a transfer/protocol timeout. |
| Abort/core privacy | **Assumed answer:** Add `LimitCORE=0`; require a separately approved target dumpability/collector policy before activation. | File-core suppression alone does not stop a piped collector. No host security-policy changes are authorized by this design. |
| Lab VM collector (decided 2026-12-01) | **User approved:** only disposable rootful podman-machine-default, explicit --approved-lab-core-collector decision-id:exact-pattern-sha256, SD-LAB-CORE-20261201 plus the hash of the entire exact approved pattern, unchanged shared-WSL2-kernel sysctls; verify one accepted proof for every unit-cgroup member after abort. | Require verified collector Storage: none; kernel pipe-failure diagnostics are not an accepted proof (user declined 2026-12-01); stored/unverified core outcome fails and retains all evidence. This does not approve or qualify any production target; its separate core-privacy approval remains mandatory before watchdog activation. |

No new crates or libsystemd linkage are proposed. Any newly required dependency,
protocol deadline, worker-adoption behavior, filesystem scope or host/cgroup
change is a separate user question; stop rather than silently expanding scope.

### Partial WSL matrix correction: stop-timeout abort (2026-12-01)

Modern report 61f1753a confirms PID 2934 was killed by SIGABRT after its eight-second
stop timeout, with Result=timeout. This was not heartbeat expiry. The partial
exclusion therefore includes incomplete-stop as well as the six watchdog/recovery
abort kinds, on both managers; all remain not_run, never passed. Remaining tests
retain their assertions and the result cannot be PASSED. The common candidate's
SendSIGKILL=no does not override a modern inherited TimeoutStopFailureMode=abort.
The harness now captures effective failure modes and unit/drop-in definitions;
no modern-only directive is added to the common candidate. The retained modern
fixture cannot be strictly cleaned without accepted collector evidence; the
previous 228-only resource-retirement exception grants no permission here.

## Modern stop-timeout correction — design only (2026-12-02)

**Status:** requested design; review and explicit user sign-off are required
before implementation or merging a unit/drop-in change. The common candidate
is unchanged by this section. CTL-011/012 and target core-privacy qualification
remain open. The prior partial-matrix abort exclusions remain in force until
the implementation and its effective-policy tests pass.

### Incident, evidence and attribution

Modern report `systemd-20261201T131823Z-61f1753a` establishes the mechanism:
PID 2934 sent clean STOPPING, entered stop-sigterm, exceeded the test's eight-second
manager timeout and received SIGABRT; systemd recorded killed/status6 and
Result=timeout. This is a **stop timeout**, not WatchdogSec expiry. The common
unit and harness rendering contain no TimeoutStopFailureMode assignment.
The upstream default is terminate, so the observed abort must not be called
an upstream default merely because our template omits the directive.

**Installed origin confirmed by the coordinator:**
`/usr/lib/systemd/system/service.d/10-timeout-abort.conf` assigns
TimeoutStopFailureMode=abort. The retirement ledger
`systemd-20261201T131823Z-61f1753a/cleanup-20261203T032732Z-3b523eca.json`
records effective=abort, that assignment/source, and resolved=true: the last
cat assignment agrees with show. This is Fedora's **type-wide vendor service.d
drop-in**, not the common mover unit, harness or upstream manager default.
Other distributions may ship another value/name or no override; inspect each
actual target rather than infer behavior from the systemd version alone.
Modern retirement completed RETIRED/exit 0; this is resource retirement, not
acceptance evidence. The cat/show/manager/package captures remain in its new
ledger after container removal.

The [v262 stop-sigterm timeout branch](https://github.com/systemd/systemd/blob/v262/src/core/service.c#L5250-L5260)
first tests the abort failure mode and enters SERVICE_STOP_WATCHDOG. Otherwise,
SendSIGKILL=yes selects SERVICE_STOP_SIGKILL; with SendSIGKILL=no it skips that
kill and enters stop-post with SERVICE_FAILURE_TIMEOUT. The analogous
[final-sigterm branch](https://github.com/systemd/systemd/blob/v262/src/core/service.c#L5311-L5321)
uses SERVICE_FINAL_SIGKILL. Thus the literal stop-sigterm constant is STOP_SIGKILL,
not FINAL_SIGKILL; neither branch's no-SIGKILL protection prevents its earlier
abort branch. This explains why our existing SendSIGKILL=no did not prevent
PID 2934's abort.

![Stop-timeout state flows](diagrams/systemd-stop-timeout-flows.svg)

### Proposed modern-only drop-in

Keep `scripts/bundle/file-mover.service.in` unchanged **by the stop-timeout fix**.
The separately approved optionB adds RestartPreventExitStatus=0 to that common
unit; this restriction does not undo that independent change.
After approval, add the separately packaged
`scripts/bundle/file-mover.service.d/99-file-mover-stop-timeout.conf`:

```ini
[Service]
TimeoutStopFailureMode=terminate
```

The directive was introduced in **systemd 246**, confirmed by the
[v246 NEWS](https://github.com/systemd/systemd/blob/v246/NEWS) and
[systemd.service version annotation](https://www.freedesktop.org/software/systemd/man/latest/systemd.service.html#TimeoutStartFailureMode=).
The version threshold is syntax compatibility, not a claim that every >=246
target is qualified. Supported qualification profiles remain pinned228 and the
pinned modern manager, with later non-WSL target evidence still required.

On 228, manually copying the drop-in anyway yields an unknown-directive warning
and the assignment is ignored; it cannot implement terminate policy there.
The selector must never select it for 228, and parser warnings must fail acceptance.
Do not change old manager defaults, insert a newer directive into the common unit,
or mask/rewrite distribution drop-ins.

### Drop-in precedence (verified against systemd 262)

The [systemd.unit drop-in rules](https://www.freedesktop.org/software/systemd/man/latest/systemd.unit.html)
separate **same-basename selection** from **application order**:

| Situation | Rule |
|---|---|
| Same basename, type-wide versus per-unit | The more specific `file-mover.service.d/` entry takes precedence over `service.d/`. |
| Same basename/specificity in several roots | `/etc/systemd/system` takes precedence over `/run/systemd/system`, then `/usr/lib/systemd/system`. |
| Different basenames | Selected files are applied in lexical order across directories; the later scalar assignment wins. Neither `/etc` nor specificity automatically makes an earlier, differently named file last. |

Therefore the old draft `10-stop-timeout.conf` was wrong for this incident:
it sorts **before** `10-timeout-abort.conf`. Use the proposed per-unit
`99-file-mover-stop-timeout.conf`, provisioned under
`/etc/systemd/system/file-mover.service.d/`, to follow Fedora's confirmed `10-timeout-abort.conf`. This 99 name follows the
only vendor timeout-mode file confirmed in the captured ledger; it is not a
guarantee about unknown vendor/site filenames.
A per-unit file with the **same** basename as a vendor type-wide file would
instead replace that basename's selection, but this design does not mask/replace
the vendor file. Another later file can still override 99. Inspect cat/DropInPaths
and require effective terminate; do not silently defeat site policy.

Acceptance must include the observed type-wide vendor 10/per-unit 99 combination, a
same-basename specificity/root case, and an intentionally later `99-zz-site-policy.conf` abort override
that blocks the timeout test. A same-specificity `/etc/10-early.conf` versus
`/usr/lib/99-late.conf` case must prove that directory priority does not reorder
different basenames. These remain future **real-manager** tests. The portable
`scripts/test_systemd_dropin_design.py` now creates the type-wide vendor abort
file and the proposed per-unit 99 fixture, checks lexical application, reproduces
the losing10 name, and demonstrates a later site override. This is not a systemd
merge/qualification pass or an installed drop-in.

### Bundle and installation selection

The current `scripts/bundle/install.sh` only copies a verified bundle into a new
versioned directory; it does not provision a host unit. Preserve that boundary.
The implementation should package both templates and a new std/shell-only
`systemd/stage-unit.sh` in the bundle's hash inventory. The installer copies that
verified material unchanged. **Selection belongs to the target provisioning
stage**, not the image builder, developer workstation or gate manager:

1. The host administrator invokes the installed staging helper on the target,
   with a new absolute output directory outside the verified bundle. It refuses
   existing outputs/symlink parents using the installation path rules. No `/etc`
   writes, daemon reload, start or enable occur in this helper.
2. Query the **running target manager** with `systemctl show --property=Version`
   (works without modern `--value`); parse one strict numeric major from Version=.
   Missing manager, ambiguous output or parse failure refuses selection, rather
   than guessing from the container/build host or the systemctl client binary.
3. Below246: stage only the common unit template. At246 or later: stage that
   same template plus `file-mover.service.d/99-file-mover-stop-timeout.conf`. Record manager
   version, selected paths and hashes in a new selection manifest. Stage outside
   the checksummed bundle so generated files do not invalidate its inventory.
4. Host administrators separately authorize/render the template's existing
   user/install/config placeholders and provision the unit plus selected drop-in.
   No service account, state or certificate provisioning is added to this change.
5. Before starting, verify the rendered unit, inspect `systemctl cat` and check
   effective TimeoutStopFailureMode=terminate on modern after daemon reload.
   Another local drop-in can override policy; a wrong effective value blocks
   acceptance/activation. Report the conflicting source; never edit it silently.
6. Repeat selection and effective-policy verification after **every manager or
   distribution upgrade**, including same-major package updates and drop-in
   changes. Record the new version/package set and assignments; the manifest is
   a point-in-time observation, not a permanent compatibility approval.

This reviewed sequence is implemented by the separate B follow-up described
at the end of this document. It grants no permission to provision a real host;
manager acceptance and target authorization remain separate.

![Install-time drop-in selection](diagrams/systemd-drop-in-selection.svg)

### Timeout, restart and custody semantics

The following paths start from **Running**. Pre-READY handling is separate
(optionB below). Set `T = TimeoutStopSec`; there is no ExecStop or ExecStopPost
in this candidate.

1. **Manager-initiated stop:** `systemctl stop` sends the initial cgroup SIGTERM.
   The app starts shutdown and sends STOPPING. The original app deadline is fixed.
2. **Notify-initiated stop:** an operator-only or error stop starts in the app,
   which sends STOPPING. On both versions,
   [stop_by_notify](https://github.com/systemd/systemd/blob/v262/src/core/service.c#L2714-L2728)
   arms the first timer and enters stop-sigterm **without sending SIGTERM**
   ([228 source](https://github.com/systemd/systemd/blob/v228/src/core/service.c#L1573-L1586)).
3. With terminate (or 228's unchanged branch) and SendSIGKILL=no, the first timer
   expiry skips SIGKILL and enters stop-post with timeout recorded. With no
   ExecStopPost, [stop_post](https://github.com/systemd/systemd/blob/v262/src/core/service.c#L2619-L2645)
   immediately enters **FINAL_SIGTERM**, sends another SIGTERM to the cgroup and
   [re-arms T](https://github.com/systemd/systemd/blob/v262/src/core/service.c#L2672-L2698).
   This is the **second** SIGTERM for a manager stop, but the **first** manager
   SIGTERM for a notify-only stop. Neither may reset the app's first deadline.
4. If the process survives the **second** timer, the no-SIGKILL
   [final-sigterm branch](https://github.com/systemd/systemd/blob/v262/src/core/service.c#L5311-L5321)
   calls `service_enter_dead(..., FAILURE_TIMEOUT, false)`: failed/Result=timeout,
   **no automatic restart scheduled**. The process can remain alive with custody.
   The [228 final branch](https://github.com/systemd/systemd/blob/v228/src/core/service.c#L2919-L2930)
   has the same no-restart outcome. Thus roughly **2×T**, plus scheduling overhead,
   elapses if the process survives both intervals; the app budget is not extended.

This surviving-through-final-timeout route does **not** schedule retry attempts
or a deferred restart when the process later exits. A successful earlier exit
can take another path governed by its real exit status/result; clean exit 0 is
protected by approved optionB. An explicit manager stop independently suppresses
automatic restart. Do not confuse these cases.

While the old process remains after failed/timeout, the test contender is a
**manual `systemctl start`**. On >=246,
[adverse_to_leftover_processes](https://github.com/systemd/systemd/blob/v262/src/core/service.c#L2914-L2933)
refuses ExecStart for this control-group/SendSIGKILL=no unit
([already present in246](https://github.com/systemd/systemd/blob/v246/src/core/service.c#L2080-L2100)).
On 228, [service_enter_start](https://github.com/systemd/systemd/blob/v228/src/core/service.c#L1710-L1745)
has **no such manager refusal**: it may exec a second coordinator in the populated
cgroup. InstanceGuard/worker exclusion must refuse that contender before custody
or payload effects. Do not assert no ExecStart on 228; assert no new admitted
instance/READY/effects and unchanged original state/epoch. A rejected contender
may exit 1 and hit the existing start limit; it is not adopted as the old owner.

Inspect the original PID/cgroup and application status until actual exit, even
if unit MainPID becomes0 or ActiveState becomes failed. Timeout is not worker
exit, rollback or guard release. No process is adopted, killed manually or
repaired to force a pass.

**Unchanged:** real liveness-watchdog expiry still uses SIGABRT because
WatchdogSignal remains omitted. LimitCORE=0, KillMode=control-group,
SendSIGKILL=no, all app/API budgets, STOPPING ordering and first deadline remain
unchanged. LimitCORE=0 is not sufficient privacy proof for a piped collector.
Production core-privacy approval and non-WSL abort qualification are still
required before watchdog activation. This fix does not qualify the shared WSL2
collector, revive the declined kernel proof, or authorize a real-host install.
The separate pre-READY Result=protocol/restart issue is addressed by approved
option B below; real-manager acceptance remains pending.

![Stop sequence and timeout outcomes](diagrams/systemd-stop-timeout-sequence.svg)

### Acceptance before re-enabling modern incomplete-stop

Implementation tests must cover all of the following, without broadening the
partial matrix's permission to cause SIGABRT:

- Portable selector boundaries245/246/228/262; unknown/absent manager; no overwrite
  or symlink acceptance; correct bundle hashes and no host-unit activation.
- Pinned228: no modern drop-in staged/installed, directive absent, original parser,
  effective settings, incomplete-stop behavior and worker exclusion unchanged.
- Pinned modern: cat shows the selected unit-specific drop-in and effective
  TimeoutStopFailureMode=terminate; deliberately conflicting local policy refuses
  the test before inducing a timeout. No directive is silently assumed effective.
- Only after that verified precondition, re-enable **modern incomplete-stop** in
  partial mode. Keep it excluded when missing/wrong; record not_run, not pass.
  228 remains on its unchanged acceptance path, with any future un-exclusion
  separately explicit in the harness; do not infer it from a modern pass.
- Capture arm-time cgroup/PID identities and core-store baseline even though no
  crash is intended. Exercise **manager stop and notify-only operator/error stop
  separately**. For the notify-only path, prove STOPPING begins the timer with no
  initial manager SIGTERM; for manager stop, record its initial SIGTERM.
- Cross the first T, require stop-post→FINAL_SIGTERM, the final cgroup SIGTERM and
  a second T. Query status after each signal and repeat private stop: the original
  app deadline/instance/epoch must not change. The final signal is the second
  SIGTERM for manager stop and the first for notify-only stop. Poll transitions
  and retain manager timestamps rather than assume one fixed sleep covers both.
- Keep the original process paused alive through **both** timers. Require
  failed/Result=timeout, no SIGABRT/SIGKILL, unchanged custody and no newly
  collected/stored core. Wait at least RestartSec plus observation slack **after
  failed** and prove no automatic restart was scheduled: unchanged invocation
  timestamps, no new manager fork/start and original PID still alive. Include
  notify-only stop so this is not masked by an explicit stop job's restart ban.
  Query failures remain unverified; this is not crash-collector Storage:none proof.
- Only then issue a manual start contender. On >=246, assert **no new successful
  ExecStart** while the old cgroup is populated. On 228, expect a contender may
  exec but must fail instance admission before READY/payload effects; preserve
  the original guard/state/epoch. Record the refusal and any start-limit effects.
  Release only the fixture pause, await actual process/worker exit, and require a
  new explicit start for recovery after the no-restart terminal timeout route.
- Check READY/STOPPING ordering and byte subset, health/transfer load, and the
  unchanged watchdog-expiry SIGABRT path on an approved non-WSL fixture. Normal
  SLES gates or a partial WSL run do not substitute for those manager cases.

### SD-LAB-RETIRE-MODERN-20261202 — user-approved resource retirement

User decision dated **2026-12-02**: retire exactly container prefix 1e902042b9b3,
bound to report `systemd-20261201T131823Z-61f1753a` and its full immutable
container/image IDs. Preserve journal, unit/cat, systemctl-show and collector
outputs before removing **only that container**; no image, volume, legacy
hierarchy or other resource operation is allowed. Save a new fsynced cleanup
JSON; never modify the original failed report. Label **resource retirement, NOT
acceptance evidence**. An unavailable collector remains unavailable; kernel
pipe-failure lines remain diagnostic-only. This permission is not a new no-core
proof or permission to retire any other incident, including interrupted 228 run
3a2156ab. The command and portable checks are in the lifecycle lab doc.

The completed retirement ledger `cleanup-20261203T032732Z-3b523eca.json`
predates the container-wide `ps` roster guard added in e2aacd60. It must not be
described as containing that later capture. The current tool requires the roster
(PID/PPID/UID/GID/state/comm) before any removal; its portable tests do not
retroactively add evidence to the completed run.

## Pre-READY clean stop — option B approved (2026-12-03)

Coordinator modern debug run `systemd-20261203T025002Z-f4f2f625` again observed
exit 0 before READY becoming Result=protocol, then restarting. In
[v262's notify startup exit branch](https://github.com/systemd/systemd/blob/v262/src/core/service.c#L4881-L4890),
a successful process exit still becomes a protocol failure when no READY was
received. **User approved option B on 2026-12-03.** The common candidate now includes
RestartPreventExitStatus=0 for 228 and modern. This is a separate implementation
commit from the stop-timeout proposal. The application readiness/exit behavior
is unchanged; manager restart policy changes as approved. Modern Result=protocol
remains an explicitly recorded expected result for private pre-READY exit 0.

| Option | Compatibility and cost |
|---|---|
| A. Send READY before a clean early exit | Both versions understand READY, but it would falsely announce readiness before the approved startup barrier. It must also precede STOPPING on modern. This reopens a safety contract; **not recommended**. |
| B. Add `RestartPreventExitStatus=0` (**user approved 2026-12-03**) | Supported since 189, so usable on 228 and modern. Both source restart evaluators check the actual main-process exit status before result-based restart policy. This prevents re-launch after intentional exit 0 while preserving exit 1 and watchdog-signal restarts. Modern may still display failed/Result=protocol: it fixes restart, not manager success classification. It also suppresses restarts for any unintended exit 0, so the existing errors-exit 1 contract stays essential. |
| C. Accept manager-specific restart expectations | No product/unit change;228 keeps no-restart and modern may restart after pre-READY private stop. Cheapest, but changes the promised meaning of stopping during startup and may consume the start budget. **Not recommended** without explicit scope acceptance. |

`SuccessExitStatus=0` alone does not fix this:0 is already a successful process
exit; the notify protocol failure is separate. Do not mark exit 1 successful.
The [modern](https://github.com/systemd/systemd/blob/v262/src/core/service.c#L2420-L2460)
and [228](https://github.com/systemd/systemd/blob/v228/src/core/service.c#L1379-L1405)
restart-prevention checks support optionB; real-manager acceptance of this
implementation is still required. Directive availability is recorded in
[systemd.service](https://www.freedesktop.org/software/systemd/man/latest/systemd.service.html#RestartPreventExitStatus=).
If a clean manager Result is mandatory, a separate operational alternative is
to require `systemctl stop` during startup; it cancels restart on both managers,
but leaves private early-stop semantics requiring an explicit user decision.

OptionB is implemented separately; the modern stop-timeout drop-in remains
**Design-only in #139; implementation approved 2026-12-08 as post-merge queue item B, after startup-speed item A (Podman lab only).** The harness now tests both: no READY, one clean STOPPING, exit 0, no new
start after RestartSec, and explicit modern Result=protocol reporting. Also test
pre-READY error exit 1 still restarts, Running clean stop does not, and approved
non-WSL watchdog SIGABRT still restarts. Do not alter the current readiness line,
first shutdown deadline or custody exclusion. It deliberately waits for two
distinct pre-READY exit 1 invocations before cancelling further retries, proving
that exit 1 still restarts. Per-PID fork/exit/notify evidence is required; duplicate
receipts, missing exits or an earlier-than5s restart fail. Each clean stop then
waits6s and requires unchanged main-start timestamp/restart count, no MainPID,
normal exit 0 and unchanged Result. Running clean stop still requires success.
The modern private pre-READY test requires protocol as its recorded Result;
it never sends a false READY or marks an error exit as successful. No new
SuccessExitStatus mapping is installed.

## SD-HISTORY-DEFER-20261204 — "Defer + fix next" (user decision)

On 2026-12-04 the user approved marking SD-WD-HISTORY-10K256 `not_run` for
both managers and all selected profiles/artifact types, with the exact reason:

> known product startup limit; writer_full_validation ~589 s measured + 5 preflight sweeps; evidence in docs/STARTUP-PREFLIGHT-COST.md

This makes #139 eligible for a PARTIAL merge after its ordinary cases pass;
it does not qualify large-history, watchdog abort, activation or deployment.
The 1,200-second bound remains unchanged. Prior failures remain failed.
After merge, the next separate PR from main is single-pass startup preflight
without repeated full validation, with before/after READ_STARTUP measurements,
then the original large-history acceptance rerun. Preserve all validation and
custody checks. [Accounting and product evidence](STARTUP-PREFLIGHT-COST.md);
[unchanged run commands and current case counts](SYSTEMD-LIFECYCLE-LAB.md).

## Post-merge decisions (2026-12-08)

The user retains display polling in SD-WD-HISTORY-10K256; it is deferred with
the whole case in #139 and must be restored through authenticated admin HTTPS
display reads, never native producer ingress, in the startup-speed PR. No
history harness behavior changes in #139 for this decision.

After #139 merges: A, the already approved startup-speed fix and full-history
rerun; then B, implementation of the reviewed >=246 stop-timeout drop-in and
effective-value refusal; then C, TLS/admin manager-owned suite adapter. Each is
a separate fresh-main small PR. B and C are approved for implementation as of
2026-12-08, **Podman lab only**, with no real-host authorization. The modern
drop-in is not implemented by #139. Full acceptance, watchdog activation and
core-privacy qualification stay open.

The four f7b2df57 partial runs and supplemental fcbfc5a1 journal recheck are
[recorded in the lab](SYSTEMD-LIFECYCLE-LAB.md#final-partial-run-record-relayed-2026-12-08).
PARTIAL headlines must name every outstanding coverage-gap ID in the report;
no absence of a gap from the headline may imply qualification.

### B implementation submitted (2026-12-10)

The user-approved stop-timeout add-on is implemented separately from the common
unit in `scripts/bundle/file-mover.service.d/99-file-mover-stop-timeout.conf`.
Bundle staging selects by running-manager Version; install.sh retains its
versioned-directory-only boundary. The read-only post-provision verifier blocks
activation on an effective-policy mismatch. In the owned Podman lab, policy
installation includes exact-byte rollback of its own new file on refusal;
no vendor/site file is masked or changed. See OFFLINE-INSTALL.md for these
separate staging/provision/verification responsibilities.

The lab now checks the precedence cases above against the actual inactive
modern unit, then restores/verifies terminate before inducing a stop. Separate
operator/manager/error incomplete-stop cases require both timeout intervals,
final SIGTERM, no new deadline, Result=timeout, retained custody, no automatic
restart, version-specific manual contender exclusion and explicit recovery.
Before/after VM no-core observations are not a crash-collector privacy proof.
228 remains unmodified. The real watchdog still uses SIGABRT. The coordinator reports all four manager/profile runs at `68a2708` passing
15/15 with PARTIAL status; SYSTEMD-LIFECYCLE-LAB.md records the run suffixes,
matching gate IDs and limits. Modern stop timeout reached final-sigterm and
Result=timeout without SIGABRT. Deliberate watchdog-abort, target core privacy,
the TLS/admin coverage gap and combined history acceptance remain open.
CTL-011/012 stay Open. No real-host provision/start/enable is authorized.


PR #143 signal-evidence implementation note (2026-12-10): v228 does not log
per-process SIGTERM sends. Incomplete-stop acceptance therefore requires fixed,
PID-scoped application signal receipts on both managers, in addition to both
manager state/time intervals and the unchanged-deadline/no-restart checks.
The qualification-only `shutdown_drain` fixture has a joined receiver thread
so signal receipts remain observable while its main runtime is paused. This
changes qualification build inputs and requires fresh gates; production signal
handling is unchanged. See the lab's 228 incomplete-stop correction record.


B acceptance record (2026-12-10): the four coordinator-reported runs at
`68a2708` are 228 debug `b98b3fee`, 228 release `94aaca06`, modern debug
`bb89a806`, modern release `851ab671`, each PARTIAL 15/15. Gates:
production `20261210T161723Z-f1687ecd`, qualification
`20261210T164633Z-486fdd8a-nfs-qualification`. These establish the tested
non-crash stop-timeout behavior on the two pinned lab profiles, not a production
core-privacy policy or full watchdog qualification. No real-host changes were
authorized by these runs. CTL-011/012 remain Open.


## A2 history acceptance restored after #140

#140 merged at a7589ed with green SLES gates and review approval. The next
Python/docs slice removes the 10K256 deferral from new matrix runs and restores
authenticated admin HTTPS Page reads concurrent with online clear. The exact
case/timeout/data/freshness obligations stay intact; /proc samples stay bounded.
History is mandatory on both managers and all selected profiles/artifacts and
vanishes from the PARTIAL headline only because it executed and passed. Abort
exclusions and every remaining coverage-gap ID still prevent qualification.
[Updated run commands/counts/evidence](SYSTEMD-LIFECYCLE-LAB.md#a2--restored-10k256-acceptance-after-140).
The coordinator reports #141 large-history passed on 228 and modern,
debug and release: each matrix PARTIAL 14/14. The 228 runs were at `fd80c8d`;
modern runs were at `8446757`. Later layout changes left 228 rendering unchanged.
See SYSTEMD-LIFECYCLE-LAB.md's final #141 acceptance record for exact run/gate
IDs and limits. Watchdog abort and SD-GAP-TLS-ADMIN-SUITES remain open; these
results grant no full qualification or deployment approval. B/C remain separate
PRs; #143 subsequently merged main normally and passed the combined runs
recorded below.


## Combined A2/B integration (2026-12-11)

#143 merges current main `5acb8286` normally, including #141 at `c129af5`
and #144. All prior A2 and B result records remain attributed to their actual
heads. The combined harness keeps restored strict history/admin display
acceptance and the modern prepared-chroot correction alongside version-selected
stop-timeout policy and its three no-crash timeout origins. It requires 17
ordinary cases per selected profile. The coordinator reports all four combined
runs at **b2d071f** passing **17/17, PARTIAL**: 228 debug
`systemd-20261211T024214Z-0c6d7b23`, 228 release
`systemd-20261211T041215Z-020bca42`, modern debug
`systemd-20261211T053408Z-ade0989b`, modern release
`systemd-20261211T071642Z-58505d33`. Large-history and all three incomplete-stop
cases passed on every profile; modern debug/release journals showed no SIGABRT
or core. Fresh gates both PASSED: production `20261211T012603Z-b911b4a6`,
qualification `20261211T015521Z-0000219a-nfs-qualification`. They include the
#144 store test/comment/format changes required by the full source-input check. No product
behavior, public deadline, candidate common unit or watchdog signal changes in
this integration; no new crate or pinned image is introduced. See the lab's
integration record for accounting, commands and combined results. CTL-011/012,
watchdog-abort/core privacy and SD-GAP-TLS-ADMIN-SUITES remain Open.
