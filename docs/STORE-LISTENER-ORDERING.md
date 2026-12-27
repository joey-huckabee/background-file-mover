# Store change-listener ordering

This small fix branches from main `9fcfead2` and is independent of #185.
Production CI run [51820495771](https://github.com/joey-huckabee/background-file-mover/actions/runs/51820495771)
reported `change_listener_fires_for_writes_not_reads`: `accept must notify`.

The operation previously sent its result inside `Store::call`'s queued closure.
Only afterwards did the owner compare `total_changes` and invoke the listener.
A caller could observe successful acceptance before invalidation/notification.
The original immediate counter assertion was valid; it is retained unchanged.

The owner now runs the database operation, invokes any required notification,
then delivers the operation's typed result through a deferred reply closure.
The result is moved, not cloned. Both success and error replies use this order.
The listener's mutex guard is released before reply delivery. Reads still do not
notify. The same SQLite `total_changes` predicate is used, so an attempted write
rolled back before the error reply can still notify: the event means **state may
have changed**, not that a transaction committed.

**Production impact:** notify fires slightly earlier relative to the caller;
it never fires later relative to the observable call result. The caller now
waits for listener completion. Callbacks already run on the sole owner and must
be quick, nonblocking and never call Store. The application's callback signals
the live-update channel; it does not gain transfer or filesystem authority.
A slow callback already delayed subsequent owner commands; it now also delays
that call's result. No timing bound is raised to hide this dependency. A callback
panic is not caught: it terminates the owner and drops the deferred reply, so
that caller receives `StoreError::WorkerStopped`, not a successful result.
The ordering guarantee assumes a callback that returns normally; this does not
add panic recovery or justify a callback with blocking/panicking behavior.

Each blocking call gains one boxed reply continuation. There is no extra owner
command, SQL statement, SQLite commit, channel, thread or dependency. Queue
capacity, claim/regular alternation and advisory hint permit lifetime remain
unchanged. Private queued-RPC benchmark helpers defer their replies too; their
assertions and timing bounds are unchanged. The reader-isolation test still
checks that async reads work while the owner/listener is blocked; only its
comment describing the old reply-first ordering is corrected.

## Controls

- The unchanged immediate notification-count/read-only control.
- A listener deliberately blocked on a bounded test channel: the write result
  cannot escape while the callback is running. The release guard unblocks it
  even on assertion failure. The caller's completion flag must be visible on
  return; no waiting is added to the original immediate-count assertion.
- A real attempted SQLite write rolled back with `ReviewConflict`: notification
  must precede that error reply, the inserted row must be absent, and the
  subsequent verification read must not notify.
- Existing real-owner lane fairness and hint/discovery interleaving controls.
- Existing async-display isolation control in both builds.

Before the fix, the blocked-listener control failed on main's ordering in
0.31 seconds: `write result returned before its listener completed`. After the
fix, all three focused listener controls passed. This reproduces and fixes the
reported race without a test-side retry or notification wait.

Native suites/SLES and independent review remain required. No schema, custody
activation, trace/RC/FR status or release authorization changes. This race is not
attribution of the separate release-blocking signal-stop exit 1.

## Worker verification (2026-12-25, supplemental)

Production and nfs-qualification workspace/all-test-target compile and Clippy
`-D warnings` passed with gate SQLite flags. Listener controls passed **3/3**;
async-display reader isolation passed **1/1 in each build**. The final emulated
store suite passed **233**, six ignored, two process-self-exec controls excluded
(`abrupt_exit_recovers_committed_work_from_uncheckpointed_wal` and
`separate_process_reopens_committed_acceptance`), in 332.91 seconds. Excluded
controls are not counted as passed. The real-owner fairness and hint/discovery
controls are included in that store run. No native throughput improvement or
performance bound is inferred from emulated test duration.

Rustfmt, diff, 199/199 trace mapping, trace-decision consistency and the 100-column
check for new Rust lines passed. Native API/TLS/SLES and independent review
remain required; the worker results are not release qualification.
