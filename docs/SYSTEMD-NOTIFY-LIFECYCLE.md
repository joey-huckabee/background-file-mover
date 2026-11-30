# Systemd lifecycle notification implementation, PR 1

Implements item 1 of the reviewed
[systemd design](SYSTEMD-INTEGRATION-DESIGN.md), from main `b80a7de`.
Coordinator-assumed decisions are dated 2026-11-30. **Runtime validation is
pending**; no actual 228/modern-manager qualification or deployment is claimed.

## Scope and ordering

Only the daemon invocation starts notifications, before runtime/worker threads.
Unset NOTIFY_SOCKET creates no notifier socket/thread or diagnostic. Existing
readiness stdout is preserved byte-for-byte. Pathname and Linux abstract @
addresses are captured as bounded OS strings; malformed values get a generic
warning without their contents. No endpoint is created, chmodded or unlinked.
Worker/helper commands remove NOTIFY_SOCKET, WATCHDOG_USEC and WATCHDOG_PID.

The existing lifecycle mutex orders real Ready and first stop. Claim, delivery
and observation loops now acknowledge entry on a bounded startup channel;
enabled source-space supervision acknowledges entry too. Readers and TLS
executors retain their existing startup handshakes. There is no new startup
wall-clock deadline. Fallible listener activation/address checks finish before
Ready commits. Stop ordered first prevents that transition; the sole sender
never emits Ready after Stopping and discards unsent superseded Ready.

Wire bytes, with no terminating newline/NUL:

- `READY=1\nSTATUS=Ready`
- `STOPPING=1\nSTATUS=Stopping`
- `STOPPING=1\nSTATUS=Stopping after service failure`

No paths, payloads, caller text or failure details enter these status messages.
Repeated stops do not reset the first deadline or send duplicate Stopping.
A later failure remains in the existing lifecycle result even if clean
Stopping was already sent. Early service errors still finish without Ready.
Explicit signal/operator cancellation is distinguished from internal cleanup:
a constructor error cannot become exit 0 merely because cleanup set the stop
flag. Requested cancellation can stay clean; an already recorded real failure
still wins.

The auxiliary thread owns only its socket and fixed phase record, never Store,
InstanceGuard or payload custody. Nonblocking sends retry the current valid
phase at a bounded cadence; failures warn once and cannot change a transfer or
lifecycle result. Potentially blocked connect/path resolution is confined to
that thread. Final drain waits at most 250 ms, capped by the existing application
stop deadline; a still-stuck non-custodial sender is left for process exit.
Custody-bearing workers still must actually exit/join before guard release.

**No watchdog implementation, WATCHDOG datagrams, progress probes, unit change,
automatic restart activation or host changes.** Do not enable WatchdogSec for
this slice. Later steps must qualify both manager generations, long history,
real watchdog behavior and the target core-privacy policy. CTL-011 stays Open.

## Checks and remaining execution

Added finite fake-socket tests cover exact pathname/abstract bytes, idle/unset,
invalid addresses, duplicate/stop ordering, failure before Ready, stopped-during-
connect suppression, full/failed send, bounded stuck-connect drain, unchanged
first deadline and explicit child environment removal. Test-only release guards
unblock simulated stuck connects even on panic. API tests add real-service
Ready/stop and failed-startup cases; the existing legacy byte test now explicitly
unsets the manager environment and checks that no notifier thread exists.

The cloud worker cannot run Cargo. Trace/L1/contract/whitespace/source checks are
portable checks only. Coordinator fmt, Clippy, unit/API/TLS runs and both SLES
gate modes are required before review. Fake sockets prove datagram/application
behavior, not actual Type=notify/NotifyAccess manager acceptance. Existing
all-release-gates-open and production-NFS restrictions remain.
