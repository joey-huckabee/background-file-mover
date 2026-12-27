# Parallel-test flake analysis

Reliability push approved 2026-11-26. Analysis only, based on main `0725d606`.
The failures and successful isolated runs are coordinator reports; raw failure
packs were not provided. No Cargo run, reproduction, system change or product
fix was performed here. R3 waits for review and coordinator approval.

## Findings and confidence

- **Confirmed shared-resource hazard:** direct-worker tests publish worker
  epochs using the test executable's PID/process group. Different fixture
  directories do not isolate group membership. A live child of another test
  can correctly block reacquisition of a fixture whose own child has exited.
  This directly explains the reported ownership symptom; identifying the exact
  other PID in each historical failure still needs captured process evidence.
- **Confirmed product availability path:** a real admin/operator read can get
  `storage_unavailable` behind slow Store work because its reply deadline is
  two seconds. This is not inherently a test-only CPU-starvation artifact.
  However, the observed 503s do not identify which timeout/error path fired.
- **Unconfirmed causes:** specific manifest/HTTP failures without their error
  text cannot be assigned to host slowness, port reuse, leaked children or a
  product defect merely because they pass alone. They remain evidence to collect,
  not tests to retry until green.
- **Known prerequisites:** three mover-fs migration CLI tests depend on a
  supplied executable (one is qualification-only); five reload unit tests
  depend on supplied TLS fixtures. Their missing-prerequisite failures are
  distinct from intermittent parallel failures.

The SLES driver currently launches each test binary through
`/usr/bin/setsid --wait ... --test-threads=1`
([driver](../scripts/check-rust-sles.py)). The reported local API runs use four
test threads; TLS uses libtest default threads, whose actual count was not supplied. Both exercise additional
in-process concurrency. A passing serial gate does not establish
parallel fixture isolation; a failing parallel fixture does not authorize
weakening production ownership checks.

## Coordinator baseline: three alternating API/TLS pairs

Reported 2026-11-26, source **0725d60 before #119**, logging OFF, WSL
namespace and gate SQLite flags. These are failure-name summaries, not the
assertion messages, response bodies or process traces. API used
`--test-threads=4`; TLS used **default threads**, not four.

| Pair | API passed / failed; duration | TLS passed / failed; duration |
|---|---|---|
| 1 | 130 / 3; 477.29 s | 32 / 0; 51.73 s |
| 2 | 130 / 3; 545.77 s | 24 / 8; 54.04 s |
| 3 | 127 / 6; 581.86 s | 32 / 0; 48.19 s |

The seven distinct API failures map as follows. A source-supported candidate
explains how a failure **could** happen, not which assertion actually failed.

| API test (suffix) | Failed pairs | Attribution from source / remaining evidence |
|---|---|---|
| `claim_children_preserve_intent_receipt_order_and_reconcile_lost_reply` | 1 | Shared synthetic process group directly fits the previously reported guard refusal; collect the interfering PID/start identity. |
| `delivery_session_checks_source_binding_and_rejects_authorization_downgrade` | 1, 2, 3 | Same hazard; highest-frequency isolation priority. No new assertion text establishes that all three failures were guard refusals. |
| `delivery_session_validates_the_copy_buffer_it_is_given` | 3 | Same hazard at repeated session acquisition; exact assertion still required. |
| `every_worker_mode_retains_explicit_local_ownership_without_parent_holder` | 3 | Publishes the harness epoch, spawns inherited-group workers and reacquires after reaping only its own child. Same hazard; 3 s descriptor ACK is a separate possible timeout. |
| `publication_child_reconciles_file_and_manifest_effects_without_database_receipts` | 3 | Direct-worker group hazard; distinguish the real failure from its intentional caught checkpoint panic. |
| `retry_budgets_ignore_concurrent_confirmed_deletions` | 2, 3 | Concurrent deletion removes private areas while retry allocation observes the same namespace. The pre-#119 full-directory comparison can reject these unrelated metadata changes. Also has startup/HTTP and 60/120/180 s waits. Need failed line, job status and stderr to distinguish allocation blocking, timeout or another cause. |
| `sustained_sender_load::timer_retries_do_not_starve_under_sustained_sender_load` | 1, 2, 3 | Both R1 strictness and the pre-#119 parent-metadata defect are applicable. Failure names cannot separate them or establish starvation. Preserve #117 diagnostics and compare after #119 plus R1. |

TLS pair 2 failed these eight tests; pairs 1 and 3 failed none:

| TLS test (under `native_listener`, admin prefix where shown) | Applicable source paths / what remains unexplained |
|---|---|
| `admin::admin_paths_under_retained_payload_roots_refuse_before_credential_io` | Initial submission/commit, stop, two negative startups with exact refusal text, then clean restart. An authenticated admin Store-read deadline cannot explain its negative-startup assertion. Need the actual failed stage. |
| `admin::admin_delete_data_is_off_by_default_and_removes_only_retained_copies` | Observer/action/completion and restart paths described below; exact route/response is missing. |
| `admin::admin_history_pages_and_detail_match_operator_status` | Two submissions/commits, a 15 s second-commit wait, login, many authenticated history/detail/settings reads and operator comparison. Two-second observer/Store latency is applicable to reads, not automatically to login or producer assertions. |
| `admin::admin_https_login_session_logout_and_boundary_precedence` | Login/session/boundary/private polling/logout paths differ; the body does not establish a shared Store-read cause. |
| `admin::admin_retry_delivers_a_reviewed_job_and_replays_its_receipt` | Collision/review, restart, authenticated reads and mutation/replay; stage and response needed. |
| `admin::live_event_stream_signals_changes_and_closes_on_sign_out` | Stream admission, 5 s ready/sign-out waits, 10 s changed-event wait, producer submission, commit and logout. Expected third-stream service_busy is deliberate. Missing events, TLS timeouts, logout timeout and Store errors are different hypotheses. |
| `live_tls_rotation_revokes_old_connections_changes_trust_and_preserves_uuid_replay` | Initial delivery, private status/reload CLI, generation/hash checks, 2 s socket-close checks, 5 s TLS I/O, replay and retention. Reload/control or close failures need separate attribution from observer reads. |
| `mixed_tls_load_and_full_json_budget_preserve_measured_payloads` | Four waves of six concurrent TLS clients, operator health under 2 s, exact certificate outcomes, 64 KiB body accepted / 64 KiB+1 rejected and commit. Scheduler pressure can violate elapsed bounds or I/O deadlines; the intended resource-protection assertions must not be relaxed without evidence. |

**The TLS cluster remains unexplained.** No supplied baseline response identifies
storage_unavailable, a bind failure, failed certificate validation or a specific
timeout. The earlier reported admin 503s establish a separate symptom, not the
cause of all eight failures here. Default TLS concurrency can amplify CPU,
Argon2, disk and worker scheduling pressure, but needs actual thread/process and
resource measurements.

API assertion unwinding can leave child processes: raw Child Drop does not
reap/terminate them, and fixture Drop only kills/waits its coordinator. Such
children could consume resources during the next suite. Distinct fixture roots
and separately established daemon groups provide no identified direct mechanism
for an old API child to hold a new TLS fixture's database lock. Do not infer a
cross-suite lock collision solely from shared executable names.

Temporal correlation is insufficient: API pair 3 was the slowest and had the
most failures, yet TLS pair 3 passed; API pair 1 also failed before a clean TLS
run. TLS pair 2's 54.04 s duration alone neither proves nor rules out contention
(early assertions may shorten a run). Compare owned-process inventories and
resource pressure across the actual suite boundary before blaming leftovers.

## Shared epoch mechanism

[`worker_epoch::prepare`](../rust/crates/mover-fs/src/worker_epoch.rs) calls
`setpgid(pid,pid)` if necessary and records the current process's group/start
identity in each fixture's `workers.json`. Its static PREPARE mutex protects
preparation, **not the lifetime of children** across tests. The direct workers
spawned by API `effect_child` inherit that process group.

[`InstanceGuard::for_database`](../rust/crates/mover-fs/src/instance.rs) refuses
both a contended physical flock and `worker_epoch::active(guard,true)` using
the same public message. The latter ignores the caller's own matching leader,
then rejects **any other live member of the recorded group**. It has no notion
of which test fixture owns that member. Thus:

1. Test A and B have different state/source/destination paths.
2. A publishes an epoch using the test executable's process group and starts
   a direct worker; B does the same using that same group.
3. A reaps its worker and drops its guard. B's worker is still alive.
4. A's next guard acquisition, or `Fixture::retire_test_epoch`, sees B's group
   member and refuses. Closing A's descriptors or waiting A's child alone is
   insufficient to drain the shared group.

A newly spawned ordinary service can also briefly inherit the harness group
before its own initialization makes it a group leader. Consequently a mutex
covering only the three named tests or only `prepare_workers()` is incomplete.
Standalone service executables establish their own groups; production is not
promising multiple independent coordinators inside one process.

There is a second limit: `group_alive` conservatively reports held if its local
`/proc` walk takes 200 ms, exceeds 16,384 observations, or encounters unknown
process evidence. Descheduling can trigger that even with separate groups.
This is fail-closed protection, not proof of a surviving child. Preserve the
failure evidence and retry only after actual ownership can be established;
do not remove epochs or treat elapsed time as proof of worker death.

## API cases

Sources: [api.rs](../rust/crates/file-mover/tests/api.rs), especially
`effect_child`, `child_reply`, `Fixture::retire_test_epoch`, `wait_manifest`,
`seed_legacy`, and each named body.

| Test | Shared resource or timing assumption found | Classification and proposed change |
|---|---|---|
| `claim_children_preserve_intent_receipt_order_and_reconcile_lost_reply` | Repeated direct Observe/Allocate/Apply children use `effect_child`'s synthetic harness epoch. Each child is waited, but another test's group member can remain when `f.start()` retires the epoch. | Test isolation defect for this symptom. Run the whole direct-worker scenario in a private test subprocess/group, or serialize all participating lifecycle/spawn scenarios. Keep durable-intent/lost-receipt assertions. |
| `delivery_session_checks_source_binding_and_rejects_authorization_downgrade` | Two sequential sessions call `effect_child`; its next `InstanceGuard::for_database` can observe another fixture's worker. | Same group hazard; isolate the whole scenario, not just each spawn. Keep binding/downgrade refusals. |
| `delivery_session_validates_the_copy_buffer_it_is_given` | Four session variants reap their own children, then reacquire the same synthetic epoch while other tests may have live children. | Same group hazard. Keep valid/default/invalid buffer cases and explicit child exit checks. |
| `publication_child_reconciles_file_and_manifest_effects_without_database_receipts` | Repeated direct payload/manifest children use the shared harness group. It also deliberately catches a checkpoint panic; that expected panic must not be confused with a leaked child or real test failure. | Same isolation hazard is present; exact historical failure location is unknown. Isolate the full publication scenario; retain phase-3 receipt/replay and exact bytes checks. |
| `every_worker_mode_retains_explicit_local_ownership_without_parent_holder` | Each of seven modes publishes the harness epoch, hands over a guard with a 3 s ACK timeout, kills/waits its own worker and immediately reacquires. The raw child is not unwind-safe. | Same group isolation defect for guard failures; isolate the whole loop and own each child through exit. An ACK timeout needs timing/log evidence separately. |
| `retry_budgets_ignore_concurrent_confirmed_deletions` | Ordinary daemon retries 64 late files beside deletion of 32 delivered retained copies. Deletion removes private namespace directories while Observe/Allocate compares directory metadata on pre-#119 main. | Concrete candidate for the approved parent-metadata defect, independent of logging; verify failed line and claim diagnostic before claiming the baseline is explained. Rerun after #119; retain zero deletion failures, handoff and debug pass-budget assertions. |
| `background_multi_file_delivery_commits_after_202_without_more_requests` | Ordinary service, no direct helper in its body. Three files plus manifest must reach visible **and recorded** commit within `wait_manifest`'s 15 s; status uses the operator path. API client read is 15 s, startup 10 s, fixture stop 5 s. | Timing/Store availability candidate, not a proven group collision for this test. Capture the actual failed assertion, service stderr and status latency. Scale only functional harness waits if scheduler delay is demonstrated; a real 503, blocked recording or incomplete custody remains a product signal. |
| `seeded_uuid_looking_legacy_job_recovers_numeric_destination_and_v1_after_restart` | `seed_legacy` explicitly publishes an epoch in the test process, performs synchronous claims, then calls `retire_test_epoch`. It subsequently uses ordinary service restarts and 15 s manifest waits. | Confirmed group hazard in offline seeding; later timeout failures need separate evidence. Isolate the entire seed-and-restart scenario. Preserve numeric destination, v1 bytes and distinct new UUID namespace checks. |
| `timer_retries_do_not_starve_under_sustained_sender_load` | Old unpaced try_send admission assumed per-sender fairness; pending replies were rejected; late confirmations could cross the 45 s sender cutoff. Also affected by the separately approved allocation-directory defect. | R1 ([#120](https://github.com/joey-huckabee/background-file-mover/pull/120)) paces retries, counts pending, preserves attempted UUIDs and adds confirmation grace. Claim fix [#119](https://github.com/joey-huckabee/background-file-mover/pull/119) is separate product work. Keep timer progress, health, strict blocked/error rejection, replay/commit/source audits and #117 diagnostics. |

The API fixture's PID-plus-AtomicU64 paths are distinct within a binary and
between processes. The fixed labels/UUIDs refer to separate databases, not a
shared replay registry. No fixed-port collision explains the ownership messages.

## TLS/admin cases

Sources: [admin fixture/tests](../rust/crates/file-mover/tests/tls_listener/admin.rs),
[native fixture](../rust/crates/file-mover/tests/tls_listener/mod.rs),
[admin routes](../rust/crates/file-mover/src/admin.rs) and
[session admission](../rust/crates/file-mover/src/session.rs).

These fixtures have separate PID/counter roots, account/state/credential folders,
service processes, sessions and ports. Common generated TLS inputs are read-only;
server credentials are copied into each private fixture. Constant account names,
passwords and UUIDs are not global application state shared by these daemons.
The admin client read timeout is **20 s**, not five; its connect timeout is 5 s.
Producer TLS and private-operator helpers use 5 s I/O waits. Startup is 15 s,
stop is 10 s, and common delivery polling is 15 s.

| Test | Sensitive paths read | Assessment and proposed change |
|---|---|---|
| `admin_https_login_session_logout_and_boundary_precedence` | Many sign-ins, session/CSRF/boundary checks, unauthenticated read-boundary checks, private delivery polling and global logout. Login runs bounded password verification. | The login handler returns service_busy for verifier timeout, not storage_unavailable; session checks do not call Store. The body admits producer transfers, not admin mutations holding the logout admission guard. Its unauthenticated admin reads refuse before Store access. Thus do not assign this test’s failure to the common Store path without its exact route/line; private status polling and logout have different paths. Preserve boundary expectations. |
| `admin_retry_delivers_a_reviewed_job_and_replays_its_receipt` | Real foreign-file collision, 15 s delivery-failure wait, offline transition to review after stopping, restart, history/retry-context reads and retry action/replay. | CPU/storage delay and two-second observer deadlines are candidates; offline Store use is after stopping, not a demonstrated live competing SQLite writer. Preserve exact replay and review/collision semantics; add route/status/log diagnostics before timeout scaling. |
| `admin_delete_data_is_off_by_default_and_removes_only_retained_copies` | Off-by-default boundary, account login/restart, preview/instance-scope reads, serialized action decision and a 10 s deletion-completion poll. | A 503 on preview/read can be observer delay; one on an admitted mutation has outcome semantics and cannot be blindly retried. Preserve proof freshness, actual deletion counts, originals/committed output and live workers. Diagnose before proposing a product change. |
| `admin_paths_under_retained_payload_roots_refuse_before_credential_io` | Submit/commit, stop, negative startup credential/account overlap checks against retained roots, then restart. | Initial operator commit wait can hit observer latency; negative refusal text/startup/cleanup must be diagnosed separately. Preserve no-credential-I/O and untouched committed-byte assertions. |
| `admin_history_pages_and_detail_match_operator_status` | Two jobs committed, many cursor/order/detail/settings reads, login and operator comparison. | Observer/Store read latency is applicable; exact status/route needed. Do not retry mutations or accept wrong history data. |
| `live_event_stream_signals_changes_and_closes_on_sign_out` | Two streams, deliberate refusal of a third, bounded ready/changed/sign-out waits and real delivery. | Capture stream admission, last event/version and elapsed phase without cookies/tokens. No proven callback deadlock; preserve limits and global sign-out. |
| `live_tls_rotation_revokes_old_connections_changes_trust_and_preserves_uuid_replay` | Private CLI status/reloads, old-socket drain, certificate changes, exact replay and retained bytes. | Separate IPC, TLS/close deadlines and operator read paths. Need failed phase, public generation/policy hash and service logs; never retry a lost mutating reload automatically. |
| `mixed_tls_load_and_full_json_budget_preserve_measured_payloads` | Six concurrent clients per wave, two-second health bound, exact TLS/HTTP outcomes and body limits. | Resource-pressure candidate; retain the responsiveness/security bounds, instrument before concluding test strictness or product failure. |
| `admin_clear_history_forgets_delivered_and_cancelled_jobs_but_keeps_files` | Delivery/commit wait, confirmation/scope reads, serialized clear/cancel, 10 s cancellation completion, restart/replay checks. | Same Store/observer risk. Keep clear forgetting and untouched-file assertions; do not resubmit actions just to hide a 503. Isolate failing route and whether it started/finished its decision. |
| `admin_file_name_search_matches_nested_paths_in_bounded_chunks` | Offline seeding of 34 jobs / 8,196 path rows; multiple authenticated searches across an 8,192-row / 1 MiB chunk boundary and query-bound cursors. | Concrete nontrivial Store read workload; a chunk is bounded in data, not guaranteed under two seconds on a busy host. Keep chunk/cursor assertions. Measure query duration versus queue wait; this is the strongest focused read-latency case, not evidence of shared UUIDs or mutable certificate fixtures. |

### 2026-12-13 CI observation: mixed TLS load / full JSON budget

Coordinator-reported recurrence in
`native_listener::mixed_tls_load_and_full_json_budget_preserve_measured_payloads`:
an admitted `i < 2` client received `Connection reset by peer (os error 104)`
at `tls_listener/mod.rs:1465` in the failing artifact. The failure was in
nfs-qualification, [run 49161615753, job 151231602767](https://github.com/joey-huckabee/background-file-mover/actions/runs/49161615753/job/151231602767);
the production job passed.

The PR under test was **#153**, whose executable test addition is the separate
JSON corpus boundary tests; it does not modify this TLS load test or relax its
admission/payload/resource assertions. This is a recurrence of the listed flake,
not evidence that the corpus or a TLS product regression caused the reset. The
precise reset cause remains unattributed; scheduler/resource pressure is still a
hypothesis, not a demonstrated explanation.

The failed job **passed on rerun, attempt 2**, with the test unchanged, as reported
by the coordinator. Keep the failed attempt in the evidence history; the rerun is
a reported successful repetition, not proof that the underlying flake is fixed.
Do not relax the test or credit a new availability guarantee from this outcome.

All these tests can compete for host CPU, disk, memory and child scheduling with other
fixture processes. Password work consumes resources, but that alone does not
identify a Store failure. Do not serialize all TLS tests and call the product
availability issue solved. Gate-only timing/performance/isolation assertions
must retain their intended bounds; a configurable local **functional harness**
wait scale should never alter service protocol deadlines or release criteria.

### 2026-12-14 local observation: stop command fails after load

Coordinator WSL-namespace debug repetitions of the mixed-load test: **14 passed,
1 failed out of 15**. The failure was at `Fixture::stop`'s `--stop` command-success
assertion (`tls_listener/mod.rs:307` in that run), after the load waves. No client
load diagnostic was reported with this failure. The failing stop command's exit
status/output and service liveness were not captured then; its cause is open.
The coordinator's fmt fix is 23bfa921; no new runtime passing result is credited
for the additional stop diagnostics below.

This is distinct from the **2026-12-13 CI admitted-client ECONNRESET** observation
above. Neither symptom explains the other, and the local 14/15 result is not a
reproduction or fix of that CI reset. Do not combine them into one failure rate
or relax the load/stop assertions to obtain a pass.

### Mixed TLS load: failure-only client instrumentation (2026-12-14)

The mixed-load test now keeps at most 26 scalar rows: four waves of six clients,
plus wave 4 indices 0/1 for the full/oversize body checks. On a parent test failure,
`MIXED_TLS_FAILURE` records wave/index, TLS version, phase reached
(setup/connect/handshake/write/read), elapsed milliseconds, outcome, I/O error kind
and optional HTTP status. Completed-client elapsed time stops at completion;
pending clients show their elapsed time at the failure snapshot. It prints nothing
on a successful run, avoiding always-on logging that can mask timing failures.

The helper preserves the original implicit handshake in `write_all`; it adds no
separate handshake round trip. A failure there is classified from rustls's
handshake state. Existing timeout errors still panic via the same client helper,
and expected refusal clients still use the same assertions. Error text, request/
response bodies, keys/certificates, cookies, tokens and credential paths are never
stored in the rows. Mutex guards do not span socket I/O; poisoned records and
failed diagnostic writes are handled without panicking in Drop.

No existing operator endpoint exposes server-side TLS admission counters, so the
failure record says `server_admission_counters=not_exposed_by_existing_operator_api`
rather than adding product metrics or another timed network operation. This is
instrumentation, not a reset-cause diagnosis or product fix. The two-second health
bound, client timeouts, four/six load shape, exact TLS/HTTP outcomes, 64 KiB limits,
commit and measured payload assertions remain unchanged. The initial local
repetitions above are retained as observations, not a fix. Four deterministic
helper tests cover client redaction/kind/phase, implicit-handshake classification
and the stop-excerpt redaction/bounds. New stop-diagnostic execution and both SLES
modes remain pending; no passing run is claimed for this revision.

### Fixture stop failure diagnostics (2026-12-14)

`Fixture::stop` now keeps its existing command/service-exit/deadline assertions,
with a `TLS_STOP_FAILURE` record embedded directly in their panic message. This
does not depend on the client recorder's Drop output being present in a captured
failure excerpt. The client recorder writes raw stderr; the supplied local
excerpt is insufficient to establish why its rows were absent. No logging or
capture cause is assumed from that absence.

On failure only, record the --stop command exit status/code, stdout/stderr byte
counts, bounded sanitized excerpts and a nonblocking service-process liveness
probe. An unsuccessful probe or missing tracked child is unknown, not proof of
exit. A later service-exit failure also includes that exit status. There is no
retry, extra status request, changed deadline or activity on successful stops.

Each excerpt inspects at most 4,096 bytes and emits at most 512 ASCII bytes.
Control JSON is projected onto known phase/numeric shutdown fields and worker
count; messages, IDs, paths and unknown values are withheld. Unstructured text
uses a fixed diagnostic vocabulary, replacing arbitrary values with redaction
markers; fixture-root tokens become `<fixture>`, and external paths are never
copied. This intentionally loses detail to avoid credential/error-value leakage.
It does not dump raw output, error strings, environment or service log contents.

## `storage_unavailable`: product path versus observed attribution

**Decision from source: this cannot be classified as merely a test artifact.**
A real operator can receive it under load with healthy SQLite. This is a product
availability/diagnostic concern, although a retryable, bounded refusal is not
by itself data corruption or proof of broken custody. Host contention may be
the trigger in these local runs; the source path is the same for a real host.

- [`operator_reply`](../rust/crates/file-mover/src/lib.rs) enqueues on the shared
  observer and waits **2 s**. A timeout/dropped reply maps to storage_unavailable;
  observer enqueue failure instead maps to service_busy. The prototype's status
  path has the same two-second bound. `status_response` also maps any actual
  Store error to storage_unavailable. Admin reads forward these results.
- [`Store::call`](../rust/crates/mover-store/src/lib.rs) feeds a **32-slot**
  channel to one SQLite-owner thread. Calls wait synchronously for enqueue and
  completion. Admission, claim/transfer commits, retry discovery, searches and
  snapshots share it. One slow operation or enough queued work can outlast the
  operator deadline; the HTTP timeout does not remove an already queued task.
- SQLite's **250 ms busy timeout** is for database-lock contention. It does not
  bound queue residence, FULL-sync/checkpoint I/O, callback time or descheduling.
  Calls sharing this one owner are not multiple simultaneous SQLite writers.
  Increasing the busy timeout without proof can keep the entire owner blocked
  longer and worsen operator latency. An actual SQLITE_BUSY/LOCKED still needs
  its error code and competing-connection evidence; fixture CPU load is not proof.
- The unchanged change callback runs on the owner after changed operations and
  bumps a watch value. It contains no logging or filesystem I/O. Examined SSE
  handlers copy the version before awaiting network writes. No callback/watch
  deadlock was identified. The state/session mutex is released before an admin
  action's Store work; a separate admission guard deliberately spans that work.
- [`logout`](../rust/crates/file-mover/src/admin.rs) can independently return
  storage_unavailable after **10 s** waiting for `logout_all_serialized` to drain
  admitted actions. Revocation already happened. Do not interpret it as failed
  revocation, roll it back, or infer a SQLite busy error.
- `instance_scope` can emit the code for a malformed/missing high-water field;
  Store-owner failure/WorkerStopped and genuine storage errors are other paths.
  Exact method/route, safe typed cause and monotonic timing are required to
  distinguish them. A larger client read timeout cannot prevent the server
  deliberately sending a 503 at two seconds.

**Proposed product work (approval required):** first add bounded, secret-safe
attribution for observer queue wait, Store queue wait/operation/commit/callback
latency, deadline expiry and safe SQLite primary/extended codes. Then introduce
reviewed bounded scheduling/admission for read-only operator work and discard
expired **unstarted reads**, so stale timed-out reads do not extend the backlog.
Give reads a bounded share rather than unlimited priority that starves claims.
This changes queue ordering and avoids obsolete read work; it must retain actual
transaction completion, mutation admission/logout ordering and guard lifetime.
It cannot preempt a stalled active fsync. A separately owned read-only snapshot
connection/thread is a larger alternative needing lifetime/snapshot review,
not an automatic R3 implementation.

Retain present public error semantics initially. Any new code, retry policy or
protocol deadline requires contract review/approval. Never cancel/rollback a
mutation just because its HTTP observer timed out, infer action completion from
a read timeout, detach a custody-owning thread, or broadly whitelist 503s in
assertions. Instrumentation and load evidence should determine whether a later
latency-budget change is justified. No runtime fix is authorized by this PR.

## mover-fs process-group test

`worker_epoch::tests::live_group_member_blocks_reacquisition_without_any_inherited_guard`
in [worker_epoch.rs](../rust/crates/mover-fs/src/worker_epoch.rs) starts a plain
`/bin/sleep` inheriting the harness group, proves the physical flock is free,
checks the live group member still excludes ownership, kills/reaps that child,
and assumes the next acquisition succeeds immediately. A different test's live
member invalidates the last assumption. The test is meaningful alone; the
parallel fixture isn't isolated. Run its entire scenario in a dedicated process
with a private group and join its exact child on every exit path. An owned-child
RAII guard must also kill/reap the sleep if an earlier assertion panics.
Do not loosen `group_alive`, ignore arbitrary group members or delete an epoch.

## Missing gate prerequisites: name and skip policy

The source identifies these three executable-dependent mover-fs unit tests in
[backup.rs](../rust/crates/mover-fs/src/backup.rs):

1. `backup::tests::migration_cli_previews_converts_once_and_preserves_original_job_without_payload_roots`.
2. `backup::tests::migration_cli_requires_fresh_verified_backup_and_ignores_fault_controls_in_production`.
3. `backup::tests::migration_cli_kill_reopens_original_or_committed_state_without_restore`
   (**compiled only with nfs-qualification**).

All call `migrate_command`, which expects `FILE_MOVER_TEST_EXECUTABLE`. The first
two are in ordinary builds; the third is not. These are the three identifiable
gate-executable dependencies, not a claim that an ordinary non-qualification
run necessarily fails all three. If the reported three refer to a different
failure list, retain that log to reconcile it rather than guessing another name.
They are not inherently SLES-only: a matching local executable/configuration can
satisfy them, as in the coordinator's native checks.

These five file-mover unit tests in [reload.rs](../rust/crates/file-mover/src/reload.rs)
all call a Fixture/certificate helper expecting `FILE_MOVER_TLS_FIXTURES`:

1. `reload::tests::cancelled_session_registry_is_independent_of_stale_queued_work`.
2. `reload::tests::activation_before_first_future_poll_still_drains_the_registered_connection`.
3. `reload::tests::admitted_work_may_finish_but_deferral_cannot_authorize_a_later_attempt`.
4. `reload::tests::certificate_expiry_is_rechecked_at_actual_admission_without_changing_host_time`.
5. `reload::tests::rejected_replacement_and_shutdown_preserve_the_active_policy`.

`localhost:8443` in that unit fixture is policy data; those tests do not bind
that fixed TCP port. They need fresh fixture DER/key files with the required
private-parent modes/local filesystem and current certificate validity.

**Recommendation:** skip with an explicit missing-prerequisite reason **only
when a required fixture variable is absent in an explicitly non-gate run**.
Do not skip when a provided executable/file is missing, stale, unsafe or malformed.
Do not generate replacement keys silently. Gate preflight must require the
variables, audited executable/feature match and complete current fixtures;
missing gate inputs must fail, never become successful skips. Return-based
runtime skips otherwise look like passes to libtest: print/report their counts
outside captured output and do not count them as evidence. The gate runner must
check required execution before adopting this policy. This is proposed R3 work,
not a skip already applied. The current driver supplies both fixture variables.

## Other resource candidates and cleanup

- **Ports:** fixtures select loopback port zero then drop the reservation before
  the executable binds. There is a real reservation/bind gap, and producer/admin
  selections can overlap before either listener starts. No supplied error says
  EADDRINUSE, so this is a candidate, not the diagnosed cause of a valid HTTP 503.
  Prefer a test-scoped allocation/start lock and narrowly handled verified bind
  collision with a new fixture/authority. Do not retry arbitrary startup errors
  or add a production inherited-listener feature as an incidental test fix.
- **Mounts/identity:** the WSL helper hides the WSLg root mirror in a private
  namespace and runs the service user. Alias/custody refusal outside that setup
  is expected safety behavior. Preserve it; never chmod operational directories
  or weaken instance checks for developer convenience.
- **Children:** raw `std::process::Child` Drop does not kill/wait. Direct-worker
  helpers normally wait, but assertions can unwind before those waits. Fixture
  Drop kills/reaps its service coordinator only; this is not proof that every
  descendant exited. A leaked or still-exiting direct child can cause subsequent
  shared-group failures and CPU contention. Use test-only RAII owners for exact
  spawned children and IPC, retaining guards until actual exit; record PID/start,
  PGID and exit proof before retiring synthetic epochs. Never pkill, group-kill
  an unowned harness group, unlink stale custody, adopt workers or repair state.

## Priorities after the supplied baseline

1. **Isolate direct workers and fix test child cleanup first.** The binding
   session test fails 3/3, and four other baseline names expose the same shared
   epoch hazard. This has a concrete source mechanism, unlike the TLS cluster.
2. **Separate already approved changes from unknown failures.** #119 is merged;
   R1 is proposed in #120. Recheck sustained load and concurrent deletion on the
   corresponding current source before changing deadlines or inferring a new
   product defect. Baseline names do not demonstrate that either fix is complete.
3. **Capture the TLS cluster and availability path before timeout changes.**
   Collect exact failed phase/route/status and Store-vs-observer attribution.
   Real operator 503s remain a product availability concern requiring approval
   for runtime changes; cluster-wide attribution is still open.
4. **Keep prerequisite handling separate.** Missing fixture variables do not
   explain these otherwise configured baseline API/TLS runs.

## Proposed R3 sequence and local experiments

1. **Test isolation PR:** put each whole direct-worker/epoch/legacy-seeding
   scenario in a private subprocess/group. A global test mutex is an interim
   alternative only if it covers *all* shared-group lifecycle/spawn paths, for
   their full duration. Add owned-child cleanup on assertion/panic. No production
   ownership relaxation. Demonstrate the old interference by holding one owned
   sibling worker alive while another fixture reacquires; then show isolation
   permits only the unrelated fixture and still rejects the real live owner.
2. **Prerequisite PR:** explicit local skip reporting and mandatory gate
   preflight/execution accounting for the eight names above. Keep malformed
   supplied fixtures as failures. No runtime behavior change.
3. **Functional wait/diagnostics PR:** capture exact failed method/route, JSON,
   service logs, PID/group/start and current lifecycle before cleanup. Scale
   only measured scheduler-sensitive harness waits, with the chosen scale
   reported; do not scale protocol/security/performance bounds or conceal 503s.
4. **Product proposal, not implementation:** bounded Store/observer attribution
   first, then a read-admission/scheduling design based on measured causes.
   Coordinator approval is required before any runtime edits.

For the coordinator's existing WSL namespace, matching executable/TLS fixtures
and gate SQLite flags (same source/build/features for each pair), compare:

```sh
# From rust/, using the already prepared local environment:
cargo test -p file-mover --test api delivery_session_ -- --test-threads=4 --nocapture
cargo test -p file-mover --test api delivery_session_ -- --test-threads=1 --nocapture
cargo test -p mover-fs --lib worker_epoch::tests:: -- --test-threads=4 --nocapture
cargo test -p mover-fs --lib worker_epoch::tests:: -- --test-threads=1 --nocapture
cargo test -p file-mover --test tls admin_file_name_search_matches_nested_paths_in_bounded_chunks -- --test-threads=1 --nocapture
cargo test -p file-mover --test tls admin_ -- --test-threads=4 --nocapture
```

For the new cross-suite question, repeat the coordinator's existing three-pair
sequence with the **same baseline source/features** and TLS default threads;
record the effective CPU/thread count and the gap between suite exit and next
start. Do not run suites simultaneously. Save full libtest panic sections and
per-fixture stderr, not just the final failure-name list. For each failure keep
method/route, HTTP code/JSON, elapsed phase, service exit status and public
PID:start identity; exclude passwords, cookies, CSRF tokens and private keys.

Take process/resource snapshots immediately before API, after API exits but
before TLS starts, and after TLS. Use an explicit ledger of the test's spawned
PIDs/start times and executable identities: record PPID, PGID, state, CPU ticks
and RSS from `/proc/<pid>/stat`, plus `/proc/loadavg` and
`/proc/pressure/cpu` if available. Absence of the old parent PID is not proof
that its descendants exited. Also record disk pressure/I/O counters if available;
CPU evidence alone cannot distinguish fsync delay. These are local diagnostic
reads, not a request to inspect operational service state.

Then compare with a run where test-owned children are proven exited/reaped
before TLS starts (prefer the proposed test-only RAII/isolation change after
approval). An
arbitrary cooldown is not exit proof. Do not kill by executable name, signal an
unowned process group, delete custody or silently clean stale sockets. If a
residual child is found, preserve its PID/start/PGID and fixture/parent ownership
proof before any coordinator-authorized cleanup. If no residuals remain, the
cluster still needs per-phase failures and resource timing; a clean process
snapshot does not rule out disk backlog or transient host contention.

These are proposed runs, not results. Preserve the first failure and its source,
feature set, method/route, elapsed times and owned-process membership. A serial
pass helps separate interference, but does not prove an isolation fix or explain
a 503. Do not run a second heavy build/test suite alongside this comparison.
A later approved barrier-controlled Store-owner test can hold work for >2 s,
queue an operator read and distinguish a pure reply timeout from an actual
SQLite lock error; no such Store pause exists in the inspected source. Test a
separate disposable second connection holding a write lock beyond 250 ms only
as an independent SQLITE_BUSY experiment, never against operational state.

## 2026-12-14 same-host API baseline and R04-3 sustained regression

Coordinator-reported local WSL namespace results, four API test threads. The
valid reruns use per-worktree Cargo target directories. These are local libtest
observations, not new SLES qualification or an attribution established by
per-phase runtime timing measurements. No run/artifact IDs were supplied.

| Head / scope | Observed result | Interpretation / remaining limit |
| --- | --- | --- |
| Main `8fe7435a`, initial same-host full rerun | **171/172**; background multi-file commit failed; sustained passed. | Preserve this first result; the cumulative background observation has its own entry below. |
| #159 `b471812e`, full API twice (pre-fix) | Sustained failed **2/2** with `no timer-driven late handoff during load` (api.rs:8252); each full run also had one other timing failure: current-size background commitment (api.rs:4228), or nested empty delivery with source-space sampling (api.rs:5079). | Likely writer-throughput regression under concurrent suite load, not an accepted flake. |
| #159 `b471812e`, sustained alone | **6/6** passed, about 70 s each. | Isolation did not establish concurrent-suite acceptance. |
| #159 `5b1be2d1`, full run A (fair claim lane) | FAILED: sustained plus `background_multi_file_delivery_commits_after_202_without_more_requests`. | The first post-fix sustained failure remains valid evidence. |
| #159 `5b1be2d1`, full run B | **177/177**; sustained passed. | Valid run. |
| #159 `5b1be2d1`, full run C | **177/177**; sustained passed. | One additional valid run. |
| #159 `5b1be2d1`, sustained alone | **5/5**, about **59–62 s** (previously roughly 70 s). | Improved isolated duration is not proof of full-suite reliability. |
| #159 `1ce31068`, full run 1 (test-only timeline) | **179/180**; only background multi-file commit failed; sustained passed. | No writer-policy change from the diagnostic commit. |
| #159 `1ce31068`, full run 2 | **180/180**; sustained passed. | Valid run. |
| #159 `1ce31068`, full run 3 | **180/180**; sustained passed. | Valid run. |
| #159 `1ce31068`, full run 4 | **180/180**; sustained passed. | Sustained **4/4** across this head's full runs. |

Two further attempts were **invalidated by a shared Cargo target directory
between #159 and main**. Exclude them entirely: they are neither passes nor
failures. Do not count them as additional attempts supporting a comparison.

Through `1ce31068`, the tally was **pre-fix 2/2; post-claim-lane 1/7;
baseline main/#157/#158 0/6**. Adding the two `ae09e357` full runs reported
2026-12-15 gives the current **post-claim-lane 2 failures / 9 valid full runs**:
`5b1be2d1` A/B/C (one failure, two passes), `1ce31068` (four passes), then
`ae09e357` (one pass, one failure). Both invalid shared-target attempts stay excluded.

At `5b1be2d1`, mover-store was **160/160**, mover-fs **81/81**; release startup
**17.03 s**, retry discovery **584 ms**, queued scope **1.72 ms**, accept **80 ms**.
See the [R04-3 report](DURABLE-DELIVERY-ALLOCATION.md#writer-contention-correction-execution-pending)
for the repeated FIFO-wait mechanism and fair-writer change. The later full-run
passes are evidence of improvement; they do not erase the first post-fix failure
or prove why that failure occurred. No sustained deadline or assertion changes.

**Follow-up, outside #159:** add runtime instrumentation for retry due times,
discovery-pass times/outcomes and writer queue depths/waits. With logging OFF,
these values are not exposed by the current service; the diagnostic timeline
marks them unavailable rather than inventing them. The follow-up is needed for
attribution of any future sustained failure, not a reason to weaken the test.

## 2026-12-14 main background multi-file commit timing flake

Test: `background_multi_file_delivery_commits_after_202_without_more_requests`.
Coordinator's same-host main `8fe7435a` full API runs (WSL namespace, four test
threads, **2026-12-14**) failed this test in **2/4** runs; it **passed alone**.
The initial reported full-run result was 171/172 with this as its only failure.
This establishes a **pre-existing main timing flake**, independent of #159's
new destination journal. Exact Store/fsync/scheduling attribution remains open;
no additional per-phase trace or artifact ID was provided.

The same test failed alongside sustained in #159 `5b1be2d1` run A and was the
sole failure in `1ce31068` run 1 (179/180). Keep it separate from the sustained
regression: baseline sustained had **0/6 failures** in the reported comparison,
while #159 had repeated pre-fix sustained failures and now two valid post-claim-lane failures.
A baseline background-commit flake does not explain those sustained failures.
Preserve the test's 202/commit/custody checks and deadlines; no relaxation or
new cause is approved by this observation.

## Validation limits

Read the named bodies and shared helpers, worker epoch/guard acquisition,
Store queue and search code, admin routing/session admission, fixture-dependent
unit helpers and the SLES runner. Relative links and whitespace are checked.
No local Cargo, timing experiment, fixture generation, installation, process
kill, product edit or SLES execution was performed. All release restrictions
and independent review requirements remain in force.


## 2026-12-15 R04-3 slow late-claim completion under concurrent suite load

At `ae09e357`, coordinator reports store 163/163, fs 82/82, TLS 39/39
(admin retry 3/3), startup 16.85 s and retry discovery 554 ms. Full API run 1
passed 182/182; run 2 missed sustained's complete timer handoff before 45 s.
The failure-only timeline saw the late files written near +2 s, probe changes
+2.1–5.6 s, and continuing source claims through +44.7 s (roughly 2.4 s spacing).
This is slow completion, not proof of a lost job or a stopped timer loop.
The log is retained locally by the coordinator; no artifact/run ID was supplied.

Code comparison against main `8fe7435a` confirms owner-turn amplification from
the new destination journal, while each source claim still consumed 8–10 separate
owner turns depending on size/timer checks. The authored optimization reduces
fresh claims to four turns, fuses receipt/normal attachment, batches delivery
reads and caches only Attached directory proofs. New-directory durability
barriers remain. See the [counts, controls and commands](DURABLE-DELIVERY-ALLOCATION.md#writer-turn-reduction-after-ae09e357-2026-12-15-execution-pending).
Per-command wait/commit latencies under that failed load are not measured; this
structural reduction is not yet proof that the runtime regression is resolved.
Three full-suite reruns and the original sustained assertions/deadlines remain
required. Do not relabel the two failures as accepted baseline noise.


## 2026-12-15 destination sync-failure fixture: non-zero signal stop under load

At #159 `3febffd9`, sustained passed **3/3 full API runs**. Run 1 failed only the
previously observed main background-multi-file timing test; run 2 passed 182/182;
run 3 failed `destination_allocations::destination_sync_failure_fences_without_copy_and_production_ignores_selectors`
at the shared fixture's signal-stop `status.success()` assertion. The requested
signal was SIGINT or SIGTERM; the old failure did not print which, the exit code,
termination signal or service stderr. At `629077d3` the destination test passed
**5/5 alone** (~15 s). No run/artifact ID was provided for these local observations.

A pending destination allocation is a custody fence, not by itself a service
failure. Healthy requested drain should exit 0; a separately recorded lifecycle
failure remains exit 1, including real persistence failures or worker panics
encountered during drain. See [the code-path analysis and bounded diagnostics](DURABLE-DELIVERY-ALLOCATION.md#writer-batching-results-and-signal-stop-investigation-2026-12-15).
The cause is unproven. Preserve the exact success assertion and deadline. New
test-only diagnostics report requested/observed signals, code and a sanitized
bounded stderr tail without waiting for EOF from surviving descendants. Do not
classify the failure as harmless timing noise or change the exit expectation.


## Stop-time delivery accounting follow-up

A delivery result used to flow into problem, binding-refusal, retry, capacity
and deferral persistence even after an operator stop had been observed by the
worker. A stopped operation could therefore consume a failure attempt or turn
shutdown-time persistence failure into a latched daemon failure. The new
Acquire stop check is immediately after delivery returns and before all of
those writes. Existing durable allocation/transfer facts remain for recovery;
no receipt is invented, uncertain row retired or syscall cancelled. Previously
latched service failures still return failure through lifecycle.result.

A qualification-only pause arms on an actual Err delivery result before
post-processing. The new API case injects payload_copy_write failure, waits for
the boundary, requests SIGINT/SIGTERM and observes Draining through the independent
control socket before releasing the worker. It requires the unchanged strict
exit-0/five-second stop check, no problem or failure/backoff row, and preserved
held source bytes. Production never reads pause selectors. The case must run
on the native qualification artifact; a production early-return is not proof.
The stop-attribution/release block stays open: this is a reviewed-code defect
fix candidate, not proof of the lost-stderr recurrence's cause.

Both-mode workspace/all-test-target compilation and Clippy passed; the two
existing first-failure/startup-error lifecycle controls passed per emulated
build. The new signal boundary case is compiled but not executed here; native
qualification execution and both SLES gates remain coordinator work.

#181 main-merge follow-up: raw capture from #179 is preserved in the signal-stop
fixture. Both-mode merged-head compilation/Clippy and six focused lifecycle/
stop-diagnostic controls per emulated build passed. The reviewer correctly notes
that a fresh daemon with no jobs cannot hit delivery post-processing: #181 does
not explain that exit-1 recurrence. Attribution and the release block remain
open; #180's accept paths are a candidate; attribution awaits raw capture. Native signal
boundary runs are still required, and no assertion is weakened.

## 2026-12-15 nested/empty source-space delivery: possible residual #159 regression

At `629077d3`, coordinator's full API run 1 passed **183/183**; run 2 missed the
10 s Committed bound in `enabled_source_space_native_sample_allows_nested_empty_delivery_without_double_charge`.
The same test failed once at `b471812`; coordinator reports no occurrence on
main in approximately eight full runs. No run ID or detailed failed-job timing
was provided. Treat the difference as a possible regression, not a proven flake.

The test delivers a nested `sub/data` and an empty file. The retained directory
journal adds real prepare/receipt barriers. A same-binary main-equivalent nested
setup control now exposes **6 main-equivalent vs 14 pre-batching vs 12 current
owner commands/file**; real-main and candidate end-to-end measurements use the
same ignored harness test with separate selected service binaries. See [the
commands, safety limits and pending measurements](DURABLE-DELIVERY-ALLOCATION.md#nested-delivery-residual-latency-controls-not-a-relaxed-bound-2026-12-15).
The 10 s assertion, polling and original test remain unchanged. Preserve the
per-parent durability proof; do not infer regression resolution from alone
measurements or erase these observations because the sustained test now passes.


## 2026-12-15 nested alone comparison confirms additional delivery latency

Coordinator compared main `8fe7435a` and #159 `1d93b62e` on the same release host,
alternating two rounds of three samples. Post-202→Committed means were **2174.5 ms
main vs 3152.0 ms candidate (+977.5 ms / +45.0%)**; admission+claim was slightly
faster on the candidate (~1276 vs ~1339 ms). This supports a real delivery latency
regression, separately from loaded test failure attribution. All raw reported
samples and qualification-only phase profiling commands are in
[DURABLE-DELIVERY-ALLOCATION](DURABLE-DELIVERY-ALLOCATION.md#measured-nested-delivery-regression-and-phase-profiling-2026-12-15).
No phase cause or post-fix residual has been measured yet. Preserve the 10 s
bound, compare profiler on/off overhead, and use writer/IPC/fsync/phase evidence
before selecting a fix. Do not classify the additional latency as noise or claim
it resolved because the sustained test passed three full runs.


## 2026-12-15 nested profile: SQLite commit cost and pending chain fix

Coordinator's qualification samples at `743c4000` / fmt `04060938` attribute
about 1000 ms to seven prepare plus seven receipt owner commits (~70 ms each),
matching the +977.5 ms same-host nested delivery regression. Object sync cost was
403 ms; other listed create/postcheck/sync work ~2.5 ms. Profile-on/off samples
show no material telemetry cost. [Exact values and the batching controls](DURABLE-DELIVERY-ALLOCATION.md#bounded-chain-batching-after-the-commit-profile-2026-12-15)
are recorded separately from earlier full-suite failures. The implementation
reduces the measured layout's allocation/normal-attach budget from 17 to 6
commits, preserving object fsyncs and whole-Prepared fencing on interruption.
After latency, loaded API/TLS and sustained-load results are pending; this is not
an attributed fix for every timing failure or the separate signal-stop symptom.
No test assertion, retry window or 10 s deadline is relaxed.


## 2026-12-15 Retiring claim recovery: unsuccessful signal stop under load

At #160 **06d0b442**, coordinator's full parallel local qualification run failed
`allocation_recovery::retiring_claim_metadata_does_not_require_the_original_source_to_still_exist`
at the post-restart `f.stop()` in support/allocation_recovery.rs:401. It passed
**3/3 alone**. Destination crash cells passed; production API passed **194/194
twice** and CI was green in both modes. These separate results do not turn the
failed local qualification suite into a pass. No local run ID, source/area cell,
observed exit code/signal or stderr tail was included in the reported failure.

The shared `Fixture::stop` already prints requested INT/TERM, observed exit
code/signal/core flag and bounded sanitized nonblocking stderr on failure,
through the #159 `stop_diagnostics` helper. Its three diagnostic controls pass
in a supplemental x86_64 emulated rerun. Preserve that complete panic on any
recurrence; no additional service logging or timing change is needed.

A pending Retiring fence alone should not turn a requested healthy stop into an
error. A separately recorded lifecycle failure, persistence failure, panic or
signal exit has not been identified here. Treat this as a known **unresolved
load-only stop-exit flake**, possibly related to the earlier destination
sync-failure stop observation, without asserting a shared cause. See
[the current PR analysis](DURABLE-ALLOCATION-RECOVERY.md#coordinator-crash-cell-rerun-and-unresolved-loaded-stop-failure).
Keep the exact success assertion and five-second bound; no product change or
acceptance of a non-zero clean stop follows from the isolated passes.


### R04-4 merge follow-up: exposure count and stop-blocking recurrence

Coordinator's final reported exposure count for the qualification Retiring-claim
`f.stop()` failure above is **1 in 25 exposures**; cause remains **unknown**.
This is the supplied aggregate, not a newly measured failure rate or proof of
harmlessness. #160 was merged into its stale #159 base; #161 landed the same
R04-4 head on main at **22fa254f**. The failure and its earlier 3/3 isolated
passes remain evidence, with no invented exit status, stderr reason or shared
cause with the #159 destination-stop symptom.

**Any recurrence is stop-blocking until attributed.** Capture the existing
status/signal/sanitized-tail diagnostic and source/area cell; do not hide it with
a retry, relax the success assertion or redefine a fenced healthy stop as exit 1.
The R04-2→R04-4 interim implementation hold is lifted by the merge, not the
standing release restrictions, remaining R04-5/R04-6 work or this recurrence rule.


**User decision 2026-12-19:** block release until this existing qualification
stop failure is explained. R04-6's exit criteria now include **"stop failure
attributed"** with the explanation/evidence recorded for review. This is an
active release blocker even without recurrence; additional green runs or the
1/25 exposure count do not close it. The recurrence rule above also remains.


### Admin/producer fixture port collision (2026-12-20)

The coordinator reported one CI failure in
`native_listener::admin::producer_and_admin_load_cannot_take_the_operator_slot`
at `tls_listener/admin.rs:194`: "admin listener must not share the producer
listener". No CI run/job ID was supplied. The fixture stops its initial producer
invocation before asking the OS for an admin ephemeral port, so that selection
can return the stopped producer's configured port. This is a fixture setup
collision, not evidence that the operator-slot assertion failed under load.

The test-only selector now rejects that port, keeping the colliding socket bound
while selecting a replacement. A deterministic control forces the collision and
also checks the already-distinct path. This guarantees that the configured ports
are different; it does not claim to eliminate unrelated processes racing to bind
ports after their reservation sockets are released. Existing load assertions and
deadlines are unchanged. Native load-test rerun remains coordinator work.

Worker verification (supplemental): production and nfs-qualification
workspace/all-test-target compilation and Clippy `-D warnings` passed with the
gate SQLite flags. The deterministic socket-selection control passed **1/1 in
each mode** under x86-64 emulation; rustfmt and both trace checks passed. These
controls do not execute the credential-backed load case or replace native gates.


### Same-host main timing observations reported 2026-12-20

The coordinator reports that main on the same host also fails timing tests
`actual_executable_handoff_restart_replay_and_reused_paths` and
`enabled_source_space_native_sample_allows_nested_empty_delivery_without_double_charge`.
Exact main head, run IDs/counts and per-phase timings were not supplied. Treat
these as baseline timing flakes for the separate full-review fix PRs, not as
failures unique to the custody work. This observation does not attribute their
mechanism or waive performance comparison for a future change. Assertions and
deadlines remain intact; the native-fact/admin-guard chunk does not alter their
claim/delivery scheduling paths.
### Nested/empty source-space test recurrence reported 2026-12-20

While reporting #168 merged, the coordinator reported one local production
failure of
`enabled_source_space_native_sample_allows_nested_empty_delivery_without_double_charge`,
followed by a pass in the next run. Exact tested head, run ID and failed-job timing
were not supplied. This is another observation of the previously recorded timing
symptom, not an attribution or proof that the earlier latency concern is closed.
The assertion and bound are unchanged. Diagnosis/fixes remain queued for the
separate full-review flake work; no runtime source-space/delivery change is made
by the migration close-checkpoint follow-up.


## 2026-12-24 logging-off proc task observation race

The coordinator identified a CI race in
`logging_off_preserves_exact_readiness_and_stderr_without_logger_resources`:
a thread can exit after `/proc/PID/task` enumeration and before reading its
`comm`, producing ENOENT. No CI run/job ID was supplied. The test now skips
NotFound for an enumerated task/comm as "thread gone"; other enumeration/read
errors still fail. The logger/notify thread absence assertions, exact readiness
and stderr checks are unchanged. This is a test observation fix, not a service
shutdown or logger behavior change.

Coordinator's #170 merge report also records native suites clean, including
qualification API 195/195 and production API 194/194 twice. The UUID HTTP
lost-reply test passed 3/3 alone and was classified as load-sensitive; its timing
assertions remain intact and no mechanism is attributed by the batch follow-up.


### 2026-12-25 proc-task observation follow-up

The #171 reviewer notes that a vanished Linux task can also return ESRCH from
`comm_show` after the comm file has been opened. The logging-off test now treats
ESRCH (Linux errno 3), like ENOENT, as an exited task during observation. A pure
filter control accepts only those two errors and rejects EIO, EACCES and EMFILE.
The parent-process liveness check and all logger/readiness assertions remain.
This is a review-found missing race case, not a new measured CI failure.

The requested-stop-as-delivery-failure and temporary-accept-error daemon-exit
findings remain queued for separate full-review fix PRs after Slice 3. They are
not attributed or repaired by the proc observer or destination custody guards.


## 2026-12-25 retry admission allocation rendezvous timing observation

For #173 (merged on main at `335cac0c`), the coordinator reports native store
224 passed, fs 84/87, TLS 40 and production API 195/195. Qualification API was
**195/196**, with `retry_admission_reads_the_clock_after_a_slow_allocation`
failing "retry did not reach Allocate" at its 20-second rendezvous deadline.
It passed **3/3 alone**. This is recorded as a timing flake, not an attributed
mechanism or a passed full qualification run. Exact native test head and run
IDs were not supplied. Startup showed no regression; numbers were not supplied.
No deadline, assertion or scheduling policy is changed by this observation.


## 2026-12-25 cold-recovery killed-worker exclusion race

Coordinator reports #176 qualification CI failed in
`allocation_recovery::interrupted_cold_create_never_fabricates_a_receipt_or_releases_custody_early`
at support/allocation_recovery.rs:338 with
`Blocked("local instance or surviving worker already owns state")`.
The helper sent SIGKILL to the worker and immediately killed/reaped its parent,
then acquired InstanceGuard and called prepare_workers. Signal delivery does
not prove the worker has finished exiting and released exclusion. No run/job ID
was supplied; coordinator reran CI, with outcome pending at this observation.

The test-only fix polls `/proc/PID` until the signalled worker is gone, bounded
at 30 seconds with a PID diagnostic; unexpected observation errors fail. The
owning parent remains alive during this wait so it can reap the worker. Only
then is the parent killed/reaped and fresh worker exclusion prepared. The
analogous destination-allocation worker-SIGKILL helper uses the same wait.
Other direct-child kill/guard cases already wait/reap the actual owned child;
the coordinator-only claim crash helper resumes its surviving child and has a
bounded exclusion wait. Those patterns are unchanged. No production exclusion,
fault selector, custody assertion or acceptance deadline is relaxed. The added
bound synchronizes test setup; it is not evidence that an unresponsive worker
may be ignored. Native crash-cell execution remains coordinator work.

Supplemental worker checks: production and nfs-qualification workspace/all-test-
target compilation and Clippy `-D warnings` passed with gate SQLite flags;
rustfmt and diff checks passed. The exact service/worker crash cells were not
executed in this worker environment; no native/SLES pass is claimed.


#178 correction: waiting before coordinator death widened the crash cut and
allowed the live coordinator to react to the killed worker. Qualification CI
deterministically timed out at directory/prepared. Both cold-create and
destination helpers now send worker SIGKILL, immediately kill/reap the parent,
then wait for worker PID disappearance before taking fresh exclusion. This
supersedes the earlier parent-alive ordering; assertions and deadlines remain.

## Temporary listener accept failure follow-up

The serve loop previously propagated every accept error with `?`, turning even
EINTR, an aborted/reset pending connection or descriptor/memory/socket-buffer
pressure into daemon exit 1. The new accept-result classifier retries these
known Linux connection/resource conditions with a 100 ms backoff. EBADF,
EINVAL, permissions and unknown errors remain fatal; endpoint validators are
unchanged. Stop observed after accept drops a just-accepted stream and drains;
previously latched lifecycle failure still determines the final result. No
connection is admitted after the observed stop. No TLS/auth/budget changes.

Both-mode workspace/all-test-target compile and Clippy passed; two focused
classifier/lifecycle controls passed in each emulated build. They cover all
listed transient errno cases, next-connection success, fatal-error propagation
and preserved prior failure during shutdown. Native listener/load/SLES checks
remain required. This fixes a confirmed error-propagation defect; the lost-
stderr SIGINT event remains unattributed and release-blocking. Accepted socket
conversion/duplication errors are separate still-fallible serve-loop paths.
## 2026-12-25 RELEASE BLOCKER: signal-stop exit 1 recurred

Coordinator's local qualification full run at #178 `f8935824` failed
`destination_allocation_crash_cells_preserve_custody_and_fence_unattached_objects`
at support/destination_allocations.rs:119: SIGINT requested, exit code 1, no
terminating signal/core, service no longer alive. This is a product error exit,
not a graceful-stop timeout. Stderr was completely redacted and the WSL /tmp log
was lost on restart. Attribution remains OPEN; release is blocked now, not only
on another recurrence. No local run identifier was supplied.

Opt-in lab capture: set `FILE_MOVER_TEST_RAW_STDERR_DIR=raw-stop-stderr` when
running the test. The value must be one relative directory name underneath each
private fixture root; absolute/traversal/multi-component/symlink or public-mode
directories refuse. On stop failure only, save at most the last 8192 bytes as
`raw-stop-stderr/stop-PID.stderr` (0600, create-new; directory 0700), sync it and
preserve the fixture root. The console reports only capture status and the
existing sanitized excerpt, never raw bytes. CI/GITHUB_ACTIONS environments
disable capture even if the opt-in is set. Off by default; successful fixtures
are removed normally. Files may contain disposable lab secrets: keep private,
never commit/upload them, inspect locally and remove the preserved fixture when
finished. Find the files under the test's temporary root; this does not protect
an ephemeral filesystem from being destroyed. Diagnostic-reader capture uses
its existing bounded text buffer (invalid UTF-8 may already be replaced).

Supplemental checks: both-mode workspace/all-test-target compile and Clippy
passed; all four stop-diagnostic controls passed in each emulated API binary,
including private opt-in, byte cap, no overwrite, unsafe-path refusal and no
console canary leak. Native signal-stop recurrence reproduction remains open.

Exit-1 audit: main propagates serve_configured's error; an operator signal only
requests shutdown, it does not erase an earlier lifecycle failure. Before READY,
configuration, custody/bootstrap, account/TLS/listener setup and readiness
supervision can refuse. After READY, endpoint validation, listener accept,
accepted socket conversion/duplication and lifecycle.result can return errors.
Worker persistence failures and supervised thread/monitor panics latch lifecycle
failure; drop joins workers and preserves those failures. Two confirmed risky
paths are queued immediately after this diagnostic patch: accepted? propagates
temporary accept errors; delivery post-processing can record problems/retry
failures after stop. Neither is yet proven to explain this lost-stderr event.
Do not mask genuine prior failures or relax any custody/shutdown assertion.


#178 SLES-container follow-up: its PID 1 is sleep infinity, so an orphaned
killed worker can remain a zombie forever. The bounded observer now accepts
NotFound or state Z from /proc/PID/stat (parsed after the last closing parenthesis).
Zombie exit has released file descriptors/locks; normal InstanceGuard and
prepare_workers checks still run unchanged. Parent-first kill ordering stays.
An existing but running worker or a malformed/unreadable stat never counts as
exited. The earlier literal PID-disappearance requirement is superseded.

#180 review follow-up: the same accept policy now applies to the operator
control listener. Its quit flag is distinct from service stop, so status/stop
commands remain available during Draining. EPERM (Linux per-connection firewall
refusal) retries; errno 65 is ENOPKG and remains fatal. Retryable non-WouldBlock
errors emit a Warn with only the static listener label and numeric errno, at
most once per 30 seconds per listener. Idle WouldBlock never logs. Tautological
lifecycle assertions were replaced with an owned accepted-value drop control;
existing lifecycle tests separately protect first-failure preservation.

Coordinator native #180: TLS passed, production API 195/195; qualification
reported cold_source_recovery_repeats_only_absent_creates_or_positive_receipts
background commitment timeout under load and the known source-space timing
flake. Recheck is pending; do not count that full run as passed or attribute
the cold-recovery failure without its evidence. No native run IDs supplied.


Queued #178/#181 review nits (2026-12-25): the worker stat observer treats ESRCH
(errno 3), as well as NotFound, as exited when reaping races the read. Zombie
handling and parent-first ordering remain; other I/O errors still fail. The
accept-path hypothesis is a candidate only; attribution awaits raw capture.
Main f7ca150's qualification/production stress runs are coordinator work and
no outcome is inferred here. The stop-attribution release block remains open.

Supplemental queued-nit checks: both-mode workspace/all-test-target compile and
Clippy passed; ESRCH/ENOENT versus EIO/EACCES/EMFILE control passed 1/1 per
emulated API build; fmt/diff checks passed. Native stress outcomes remain open.

### Main stress follow-up reported 2026-12-25

Coordinator reports main `f7ca1509` completed three qualification and two
production full runs with `FILE_MOVER_TEST_RAW_STDERR_DIR` enabled: all five
clean, with no stop failure or timing flakes. No run IDs were supplied. This is
supplemental non-reproduction evidence, not attribution of the earlier SIGINT
exit 1; the stop failure remains unexplained and release-blocking.

The [quarantine failure-routing follow-up](CUSTODY-FAILURE-ROUTING.md) prevents
future per-job Quarantined result writes from latching a daemon failure. Records
are still inactive, so that future path cannot explain the recorded main
recurrence. Other storage errors and pre-existing lifecycle failures remain
fatal; the raw-capture setting and assertions are unchanged.

## 2026-12-25 Store listener reply/notification race

Coordinator reports production CI run
[51820495771](https://github.com/joey-huckabee/background-file-mover/actions/runs/51820495771)
failed `tests::change_listener_fires_for_writes_not_reads` at tests.rs:3278,
`accept must notify`. `Store::call` sent the result inside the operation, before
the owner's change-listener step. Thus the caller could legitimately win the
race against the immediate counter assertion. A bounded blocked-listener
control reproduced the early result on main `9fcfead2` (0.31 s).

The [ordering fix](STORE-LISTENER-ORDERING.md) moves result delivery after the
existing notification step. The immediate assertion stays; rolled-back writes
still may notify. The new control pins callback completion before the caller
can observe a result. Queue fairness and SQL/commit counts do not change.

The coordinator suspects this also caused #184's earlier unnamed store-lib
failure. No identifying log was supplied for that run, so that association is
unverified. Do not attribute the separate SIGINT exit-1 release blocker to this
race. Native confirmation of this fix is recorded when supplied; worker
compile/emulation controls are supplemental.

## 2026-12-25 #185 qualification: unattributed SIGTERM-hang form

Coordinator reports `allocation_recovery::cold_recovery_never_adopts_changed_missing_nonempty_or_unreceipted_objects`
failed at claim_allocations.rs:92: graceful shutdown timeout, requested `-TERM`,
status signal 9 (SIGKILL), `raw_stderr_capture=disabled`. The harness killed it
at its five-second deadline; this differs from the daemon's prior exit-1-on-
SIGINT form. The fixture allows a 60-second drain, so a drain exceeding five
seconds is a candidate explanation, **not confirmed**. The reviewer found this
occurrence is not linked to #185. It did not recur in **60/60 reruns**; those
reruns do not erase the original failure or attribute it. No run ID/head was
supplied for this occurrence.

Saved coordinator-local evidence: `bfm-logs/evidence/pr185-sigterm-hang.log`.
The worker has not read that local file; the above is the supplied observation.
The release-blocking stop failure remains open until explained.

[Stop-latency diagnostics](STOP-LATENCY-DIAGNOSTICS.md) now add a bounded, safe
per-thread deadline sample before SIGKILL and fixed signal/stage receipts. The
five-second harness deadline stays unchanged. These are attribution tools, not
a shutdown fix, acceptance evidence, or permission to extend the deadline.

## 2026-12-25: read snapshot correctness test deadline (suspected)

The coordinator reported one failure in 236 store-lib tests at
`read::tests::snapshot_does_not_mix_commits_and_the_next_transaction_is_fresh`
(`reader.query(...).unwrap()`, read.rs:519); alone it passed 20/20. The returned
error was not retained. #188 does not modify mover-store. No query error is
attributed from these observations alone.

Code inspection: `Budget::check` returns `WorkerStopped` on deadline expiry;
`Reader::query` checks again after the test's `after_snapshot` hook, which waits
for a synchronous writer `accept` commit. The old shared test budget was one
second. Load-delayed commit/scheduling is a plausible cause, not confirmed;
SQLite/I/O failures cannot be excluded without the error. No monitor interrupts
this particular query. Snapshot consistency is the assertion, not latency.

The shared non-timing read-test helper now uses a test-only 60-second budget,
including read-only/identity, cursor, cancellation and post-interruption reuse
checks. The long-SQL interrupt test retains the production constructor and its
one-second cap. A deterministic expired-budget control pins `WorkerStopped`,
reader health and the production cap. Snapshot failure panics explicitly include
the returned error. No production read deadline, retry or assertion is relaxed.

The same test-only change counts readable-but-unparseable proc stat records as
errors while retaining their other fields and `state=unavailable`. Its control
pins the combined unreadable-field/malformed-stat error count and redaction.

Worker checks for this test-only change: store-lib **237 passed, 6 ignored**;
read controls **7/7** and stop-diagnostic controls **6/6** in each build mode;
production/qualification workspace all-test-target compile and Clippy passed.
Fmt, diff and both trace checks passed. Ignored measurements are not passes;
this is supplemental evidence, not the native API/TLS/SLES qualification pack.

## 2026-12-26: #190 SIGTERM timeout explained; approved stop thresholds

Coordinator attribution from one sample: **SIGTERM timeout explained: a host
disk-write stall under parallel load (mover-sqlite in D at jbd2_log_wait_commit,
delivery join waiting) outlasted the test's 5 s deadline; the daemon's own 60 s
budget was not exceeded; one sample.** The worker does not infer that every hang
shares this cause. The exit-1-on-SIGINT form is still unattributed and
release-blocking; no release criterion is waived.

User decision 2026-12-26 replaces the five-second fatal harness deadline with a
five-second sample/warning and thirty-second sample/SIGKILL/failure, for all API
Fixture stops in both modes. Numeric-only I/O pressure accompanies both samples
when available. No six-second optional sample, tmpfs relocation or reduced test
threads. The fixture's sixty-second daemon budget and failure on nonzero exit
are unchanged. This supersedes earlier promises not to relax the test deadline;
see STOP-LATENCY-DIAGNOSTICS.md. Activation stays OFF.

## 2026-12-26: nested parallel destination commitment (suspected host load)

Coordinator qualification stress on main 41d4241, four test threads with raw
capture: run 1 failed
`destination_allocations::destination_allocations_cover_nested_parallel_files_and_restart_replay`
at api.rs:4475 (`wait_manifest`, background commitment timeout, 15 seconds).
Run 2 passed 202/202. Evidence is coordinator-local:
`bfm-logs/evidence/main41d4241-nested-alloc.log`; the worker did not inspect it.
This resembles the earlier background-multi-file helper timeout, but host load
is suspected, not confirmed; no product cause is attributed.

The helper now reports the last observed HTTP/state/condition plus a failure-only
status probe and COMMITTED.json existence. The probe allows only known labels,
reads at most 64 KiB, uses 250 ms connect/write and 2 s read socket timeouts, and prints
only I/O error kinds on failure. Per-I/O timeouts are not a hard total probe
bound. It never prints bodies, paths or credentials. No extra HTTP traffic is
added to successful polls; a probe result after the deadline cannot pass the
test. The 15-second commitment deadline is unchanged. Per the user decision below,
the API stop policy warns at five seconds and fails at thirty seconds. A longer nested-fixture deadline remains only a possible later choice.

Worker checks: two safe-summary/socket-probe controls passed per build; the
qualification nested allocation/restart scenario passed once. Production and
qualification workspace/all-test-target compile and Clippy, fmt/diff and both
trace checks passed. These supplemental runs do not attribute or reproduce the
original full-suite failure, and are not SLES/full-suite qualification evidence.


#192 warning visibility review correction: direct stderr writes bypass libtest
capture; successful isolation parents replay only strictly validated slow_stop
records from their bounded child log. The shared closed parser validates fixed
prefix/keys, numeric fields, thread/kernel vocabulary and PSI values before both
initial emission and replay. Simulated-threshold passing controls in normal and
isolated modes make the warning visible without --nocapture. The manifest probe
read timeout is now two seconds (connect/write remain 250 ms); no deadline or
activation change is introduced by this correction.

## 2026-12-26: retry Allocate rendezvous races its own missing deadline

Coordinator: retry_admission_reads_the_clock_after_a_slow_allocation timed out
at rendezvous/ready (20 seconds), 1/5 isolated runs on #193 and 1/10 on main
047af0d, single-threaded. Logs are coordinator-local
`bfm-logs/evidence/pr193-retry-admission.log` and
`bfm-logs/evidence/main047af0d-retry-admission.log`; worker did not inspect them.
This is not classified as parallel host load.

Code ordering explains a race: the old fixture created a four-second missing
window, stopped/restarted the daemon, wrote the file only after startup, then
needed timer discovery and one-second settling before reaching Allocate. The
periodic retry interval is two seconds after a discovery pass ends. Those phases
can consume the window before the intended pause; admissible() then persists a
block, so ready will never appear. The PAUSE selector is inherited by the retry
child and the hook runs before directory creation; no hook change is needed.

The fixture now arms the hook before creating the missing fact, after READY,
and uses a thirty-second retry window, longer than the unchanged twenty-second
rendezvous bound. It requires Allocate to arrive before the stored deadline,
keeps the child paused until the actual recorded deadline passes, then releases
and retains the original blocked/no-intent/no-allocation/source-preservation
assertions. A stale pre-allocation timestamp would still wrongly admit, so the
clock-read assertion is preserved. No runtime clock override or state edit is
used. Deadline waits are bounded; the go file is released on unwind. Rendezvous
failure prints safe status/state/condition, deadline and blocked fields. Normal
execution now takes about thirty seconds rather than sleeping a fixed five.

Worker checks for A: focused qualification scenario **1/1**, 34.29 seconds;
production/qualification workspace all-test-target compile and Clippy passed;
fmt, diff and both trace checks passed. This single run is not a recurrence-rate
claim or a full native/SLES pack. Production's feature-disabled early return is
not counted as coverage of this qualification-only scenario.

## 2026-12-27: API fixture port collision after a crash/restart

Coordinator #194 qualification, four threads:
`destination_allocations::destination_allocation_crash_cells_preserve_custody_and_fence_unattached_objects`
failed at startup with exit 1 and Address already in use (os error 98).
Local evidence: `bfm-logs/evidence/pr194-crash-cells.log`; worker did not inspect
that file. No specific conflicting process is attributed from this report.

Code inspection confirms the fixture obtains an ephemeral port by bind-0 and
immediately drops that listener, leaving an unreserved gap before the daemon
binds it (including restart). In the pinned Tokio 1.53.2 Unix listener, bind sets
SO_REUSEADDR; ordinary TIME_WAIT alone therefore does not explain this failure.
A listener is close-on-exec and crash helpers already wait for worker exclusion;
there is no code evidence that a surviving worker held this listener. The
confirmed test-harness race class is competing live binds, not proof of which
process caused this occurrence.

Port-reselection is now narrowly enabled for initial plain, undiagnosed fixtures
before any caller can retain their address, and explicitly for the destination
crash-cell matrix (which joins senders before restart and does not pin the port).
Fixed-port/custom-command/diagnosed fixtures retain their original policy. After
an exited/reaped child's exact address-in-use startup error, choose a new port,
update only config bind/address, and retry, at most eight attempts. Other errors,
startup timeouts and exhausted retries still fail. No state/custody files are
removed, and no stop deadline, test threads or production socket setting changes.

Before trusting health for reselectable starts, match the listener socket inode
from /proc/PID/net/tcp to an fd of that exact daemon PID. This prevents another
fixture's healthy response from being counted as ours while our daemon fails to
bind. The deterministic control holds a foreign socket on the selected port,
requires a new daemon-owned port, and verifies that the foreign port is not owned
by that daemon. This uses Linux proc metadata already required by the fixtures;
no unrelated socket/path data is printed. Activation stays OFF.

Worker port checks: qualification held-port control 1/1 and nested parallel
allocation/restart control 1/1; production/qualification workspace all-test-target
compile and Clippy, fmt/diff and both trace checks passed. An initial regression
control wrongly assumed PID+1 could not share the parent's descriptors (it can
be a libtest TID); corrected to compare the actual daemon PID against the still
held parent socket. No production assertion was relaxed. Full suites/SLES remain
coordinator evidence; this is not attribution of the original conflicting PID.

## 2026-12-27: TLS descriptor handoff errors (candidate, not attribution)

Full-source review identified two unclassified fallible descriptor operations
inside each admin/producer TLS accept branch: into_std and try_clone used `?`,
so a dup EMFILE could return from serve_inner with exit 1. This is a candidate
for the unattributed exit-1-on-SIGINT form; neither the redacted historical excerpt
nor this fault-injection result attributes that occurrence. Release remains
blocked on explanation of that form.

TLS handoff now owns the stream through both operations and passes the combined
result through accept_policy. Temporary resource/connection errors drop that
connection, warn through the existing rate-limited listener warning and back off
100 ms before another loop iteration. Stop-time errors/streams are discarded by
the same policy; genuine unknown/fatal errors retain that policy's fatal handling.
No endpoint validator or custody failure is suppressed. RAII retains/releases the
existing TLS-role and request/network permits without a new queue or dependency.

The qualification-only FILE_MOVER_QUALIFICATION_TLS_FD_FAULT selector injects a
single EMFILE at admin_into_std/admin_clone/producer_into_std/producer_clone per
service instance. Production compiles this control out. Actual daemon TLS tests
require the selected first connection to close, the same child still alive, then
later admin/producer and private operator responses. Producer GET /api/v2/jobs
still returns 405; unauthenticated admin session returns 401; operator health
returns 200. Initial new controls mistakenly expected producer /healthz to return
200, but it correctly returned 403; corrected the route/expectation without
changing the existing audience policy. No runtime deadline or activation changes.

Worker evidence: qualification real-service descriptor controls 2/2 (four injected
operation/audience cases); full qualification TLS suite 42/42 in 53.88 seconds;
accept-policy controls 3/3. Production/qualification workspace all-test-target
compile and Clippy, fmt/diff and both trace checks passed. Generated disposable
credentials were used locally; these are supplemental, not SLES gate reports or
attribution of the historical stop failure. Activation stays OFF.

## 2026-12-27: missing readiness line is a reproduced product log-loss race

Coordinator reports CI run
[52069506170](https://github.com/joey-huckabee/background-file-mover/actions/runs/52069506170),
nfs-qualification on #200 `314ab353`, failed
`enabled_logging_keeps_secrets_out_of_private_leveled_files_and_refuses_root_overlap`
at api.rs:3509. Its private service.log had source policy, timer debug and job 1
delivery start/completion, but no `level=info code=service_ready`. The service
had served and delivered. The coordinator reran CI; outcome not yet supplied.

Code reading finds that the original shared limiter drops **any** event if
try_lock contends, even the one-shot readiness event. Delivery/claim threads
already run at that point. A deterministic actual-dispatch control on main
`5752b24b3` held the limiter across readiness emission: it failed with an empty
file sink (`readiness was silently discarded`, 0.00 s). This proves a product
loss mechanism consistent with the CI symptom, not the exact uninstrumented CI
interleaving. It is not attributed to host-load timing or port reselection:
this test uses the uninitialized fixture with retry disabled, and TCP bind is
before logger installation. The normal file handshake precedes readiness;
readiness uses both leveled sinks, not a different route. Detailed alternatives,
limits and the fix are in [LOGGING.md](LOGGING.md#readiness-log-loss-investigation-2026-12-27).

A reserved one-shot priority mailbox removes limiter/queue-policy loss for this
Info event without blocking service work. The original file assertion remains;
exactly one readiness line must now also name the actual serving PID. Ordinary
lossy diagnostics, privacy, OFF output, bounded shutdown, file-failure policy and
record activation are unchanged. This does not attribute the separate exit-1-on-
SIGINT release blocker or close a release gate.

Worker post-fix evidence: **12/12 logging controls per build**, private-log API
control **1/1 per matching build**, qualification file-mover lib **204/204** with
throwaway TLS fixtures; both-mode workspace/all-test-target compile and Clippy,
fmt and trace checks passed. Main's deterministic contention control had failed
before the change. These are supplemental, not the coordinator CI rerun or SLES
qualification, and no rate/frequency claim is inferred from the focused passes.
