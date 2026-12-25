# R04-5a Slice 3: cancellation settlement and real action handlers

This follows #174 (merged at `9cb10751`). Persisted custody records remain
refused; this is another actor/test increment, not record activation.

## Settlement and diagnostics

`settle_cancellations` excludes Fenced/Resolved jobs in its pending-row query,
inside the existing immediate transaction, before busy callbacks, typed job
materialization or mutation. A marked pending row must neither become Cancelled
nor be dropped when the job committed first. Ordinary pending cancellations
still settle. This preserves cancellation facts independently of the eventual
quarantine record validator's eligibility rules.

A four-cell store control covers Fenced/Resolved × unfinished/committed. It
asserts exclusion before the per-job callback; claim-active and worker-busy
rounds change no table. An ordinary job then settles with exactly its expected
state/time fields changed, while all of Q's facts and the other tables remain
unchanged. Opaque test markers still refuse on reopen. Committed Pending rows
model the existing cancellation-vs-commit race; ordinary `admin_cancel` still
skips committed jobs.

Retained-source discard now reports `job_quarantined` for the Quarantined
snapshot error, rather than collapsing it into `store_error`. Other storage
errors retain that fallback; a pure mapping control protects both branches.
No effect is dispatched on either error.

## Real Retry/Clear handler controls

The new file-mover unit tests call the actual async `retry` and `clear_history`
functions. They replace the earlier copied batch-loop test, retaining the small
single-conflict/transient-error normalization control. Test sessions exercise
real authorization, CSRF, per-occurrence session gates, retry-context decoding
and clear confirmation verification. The fixture mints a test session through
internal session primitives; it does not test password verification or TLS.

A channel-based operator stub supplies the same typed quarantine response used
by the real store bridge and maintains a small test ledger. The tests assert:

- [A,Q,B] reaches the operator in order; A/B are processed, Q is unchanged, and
  both handlers report exactly two processed and one skipped occurrence.
- A single Q returns 409 `job_quarantined`, with no fabricated counts.
- Missing session, wrong CSRF and missing action proof/context refuse without
  applying an occurrence.
- A genuine middle-occurrence 503 remains an error: A stays applied, Q/B stay
  unchanged, and B is never dispatched. It is not normalized into a skip.

These are **real handler tests with a stubbed operator boundary**, not a full
persisted-marker HTTP/SQLite/restart test. Store guard tests independently cover
both marker states and unchanged native rows. The stub ledger is not custody or
restart evidence. Full authenticated listener-to-store tests with valid stored
records, both marker states and restart remain required before activation.
No public test hook, dependency, runtime listener or certificate/key fixture is
added; no shipped TLS or authentication policy changes.

## Startup/performance boundary and remaining work

No startup call site, validation sweep or per-history-job quarantine lookup is
added. Settlement's existing pending-cancellation query gains an indexed
job-marker exclusion. There is no new owner command, COMMIT or fsync. These are
code-path observations, not a measured startup/throughput result.

The startup continuation guard still needs to operate on unresolved allocation
units/dependency sets or a bounded marker projection, **not new per-history-job
marker probes**. Problem/diagnostic/clock-anomaly writers, derived accounting,
source object/private-name fences and pre-quarantine NFS pathname holds remain.
Complete typed records, offline commands/proofs/crash controls and the full
listener/store/restart matrix also remain before foundation refusal can lift.
The requested-stop/delivery-failure and temporary-accept/daemon-exit findings
remain separate full-review fixes after Slice 3. The existing release-blocking
stop-attribution requirement is unchanged. No trace, RC or FR gate closes.

## Remaining response-mapper review follow-up (2026-12-25)

The next small follow-up extracts result mappers for resume, missing-reset,
delete preview and delete start. Direct controls pin each Quarantined result to
409 `job_quarantined`, not retryable, with no custody release; an ordinary
storage error remains retryable 503. Successful resume/reset receipts and
no-work deletion responses retain their payloads. Store calls, parsing, startup,
persistence and public vocabulary are unchanged. This closes a mapping-test gap,
not persisted-marker restart qualification or record activation.

Coordinator reports #176 approved, awaiting its final CI job: custody units 4/4,
TLS passed, qualification API 196/196 and production API 195/195. No native run
IDs were supplied. Those results are #176 evidence, not this follow-up's native
gates. Remaining actor/typed-record and persisted-marker restart work stays open;
no foundation bypass or startup per-history-job marker lookup is introduced.

Supplemental worker verification: both-mode workspace/all-test-target compile
and Clippy `-D warnings` passed with gate SQLite flags; both new controls passed
2/2 in each emulated build. Rustfmt and trace checks passed. Store/schema code
is unchanged, so the store suite was not repeated. Native suites/SLES and
independent review remain required; no new Rust line exceeds 100 columns.

## Worker verification (2026-12-25, supplemental)

Production and nfs-qualification workspace/all-test-target compilation and
Clippy `-D warnings` passed with gate SQLite flags. The two real-handler tests,
discard-reason control and normalization control passed **4/4 in each emulated
build**. Final x86-64 emulated store suite: **227 passed**, six ignored, two
process-self-exec controls excluded; this includes the new settlement matrix.
Rustfmt, both trace checks and the structural contract checker (123 fixtures,
19 operations) passed. All new Rust lines are at most 100 columns.

Native API/TLS/SLES and independent review remain coordinator work. These unit
results do not qualify persisted-marker HTTP/SQLite/restart behavior, remote
settlement, a target filesystem or a release.

## Coordinator #175 merge report and result-mapping follow-up (2026-12-25)

#175 merged at `8cbd9165`; reviewer approved. Coordinator native results:
store 229, fs 84/87, TLS 40, qualification API 196/196, production API 195/195.
Startup samples were main 16.41/16.24 seconds and #175 15.92/17.02 seconds;
the coordinator reports no average regression. Exact run IDs were not supplied.

The follow-up extracts `clear_result` and `retry_result` from the actual store
response wrappers. Direct controls exercise Err(Quarantined) versus
Err(CorruptState), including status, code, retryability, job ID and custody flag.
Retry's specific error mappings, all success outcomes and the replay flag are
also checked. The existing real-handler channel stub now supplies Store results
through these same mappers, and the admin JSON bridge checks both mapper paths.
Thus changing Quarantined into the generic retryable 503 fails tests at the
actual store-error/response boundary, rather than only testing a prebuilt 409.
No store call, persistence rule or API envelope changes.

Persisted-marker restart coverage is still open. The foundation deliberately
refuses all nonempty custody records on Store/StateInspection reopen. Valid
record decoding, remaining startup/diagnostic/accounting/source-fence guards
and the listener/store/restart matrix must be completed before that refusal is
lifted. Do not add a runtime test bypass or count an opaque-marker refusal test
as successful operational quarantine recovery. No startup lookup or release
status changes in this mapping follow-up.

Mapping follow-up worker verification (supplemental): production and
nfs-qualification workspace/all-test-target compilation and Clippy `-D warnings`
passed with gate SQLite flags. The three direct mapper controls, two updated
real-handler controls and the admin JSON bridge control passed **6/6 in each
emulated build**. Rustfmt, trace checks and the structural contract checker
(123 fixtures, 19 operations) passed. No new Rust line exceeds 100 columns.
No store or schema code changed, so the store suite was not repeated for this
mapping-only follow-up. Native API/TLS/SLES and independent review remain.
