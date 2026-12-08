# Large-history confirmation 503 investigation

Status: code-path analysis and diagnostic harness update, 2026-12-08. No product
change; the failing run did not capture the response error code, so its precise
cause remains unconfirmed. Large-history acceptance remains failed, not waived.

The coordinator's 228 debug run `systemd-20261208T152946Z-e8d19949` passed 12/14
cases and failed both large-history cases at the clear-history confirmation GET.
It used passing gates `20261208T141234Z-9c45a0dd` and
`20261208T144250Z-697d5adc-nfs-qualification`. Startup succeeded: one measured
instance reported daemon preflight 87.4 s, writer full validation 63.2 s and
startup validation/readers 163.4 s. Dataset construction took 57 s; database
copies took 0.7/8.2 s. The failure was around 328 s into the case. Those numbers
are coordinator measurements, not an isolated measurement of the failing query.
Cleanup was clean. No service error lines were reported.

## What the code establishes

- The harness selects **32 IDs per request**, in 313 batches, followed by a
  singleton confirmation. It does not request a 10,000-ID confirmation page.
  Even the longest request target is below 256 bytes.
- `admin.rs::confirmation_query` accepts 1–256 IDs. Invalid selections return
  400; the observed 503 is not that validation result. This is confirmation
  mode of the list route, not paginated display mode.
- `admin.rs::confirmation` calls `instance_scope`, which dispatches
  `Observation::RetryScope` through the existing observation thread and writer.
  Clear-history confirmation does not load the selected jobs. Its scope needs
  `Store::instance_id` and `Store::job_id_high_water`, small metadata queries.
  It does **not** use ReadStore. Authorizing scope reads must stay on the writer.
- `lib.rs::operator_reply` returns `service_busy` if the bounded observer queue
  refuses the request, or `storage_unavailable` if the response does not arrive
  within 2 s. `retry_scope_response` also maps store errors to
  `storage_unavailable`. Thus that code alone cannot distinguish writer queueing
  from an underlying SQLite error; absence of stderr errors does not rule out
  either. The independent display poll does use ReadStore.

## Product-side hypothesis requiring measurement

`mover-store/src/missing_retry.rs::missing_retry_jobs` performs one writer-owner
command: select every job with a missing or claim row, then fully `load` each job
before filtering `Handoff::Ready202`. This fixture has 10,000 settled, fully
claimed jobs / 2,560,000 files, so discovery loads the entire history even though
it should return no retry work. `file-mover/src/missing_retry.rs::Retry::pass`
invokes discovery on a 2 s schedule. The 16-child-operation pass budget does not
bound this store command. It can monopolize the writer while a metadata scope
request waits. Repeated discovery can also compete with clear batches.

This unbounded command is a product scalability concern on main, independent
of the startup optimization. It is a plausible cause, **not yet a measured
attribution of this 503**. Startup's 63.2 s validation is a different operation;
it must not be presented as the discovery duration. An already executing clear
transaction or another writer command can also delay scope requests.

A possible separately approved fix is authoritative SQL candidate filtering
before typed reconstruction, and/or bounded discovery pages that yield the
writer between pages. It must preserve incomplete/uncertain claim recovery and
cancellation semantics. Moving scope authorization to ReadStore, extending the
2 s public deadline, silently retrying the failing acceptance request or reducing
the fixture would conceal the limitation rather than measure it.

## Next capture

The harness now checkpoints each login/confirmation/clear attempt: fixed
operation, sequence, selection count and first/last numeric IDs, target byte
count, HTTP status, elapsed time and an allowlisted public error code. It never
records the response body, cookie, CSRF or confirmation token. Unknown error
strings become a fixed sentinel. Display failures also expose only an
allowlisted code. Transport failures record their exception class and elapsed
time. The first action failure takes one bounded, read-only `/proc` sample of
the original main PID (stat/wchan/kernel stack/io; no environ/cmdline).

Rerun 228 debug first with the same gates and logging unchanged. Inspect
`history_admin_requests` and `history_admin_failure_proc`. A near-2 s
`storage_unavailable` supports deadline queueing; immediate `service_busy`
identifies admission refusal. Neither alone identifies the monopolizing command.
Timing includes TLS/Podman overhead, not isolated SQLite execution. A separate
Store-level benchmark of `missing_retry_jobs` on this exact settled fixture,
with a scope request queued behind it, would measure that hypothesis directly
if the next capture supports it. No Rust instrumentation or product behavior
was changed in this diagnostic update. The 1,200 s startup bound is unchanged.
