# Rust increment 174 — startup validation passes (product slice)

Authorized 2026-12-04, started after #139 merged at f8575f4e. Display-read
acceptance retained 2026-12-08. No runtime dependency, schema, configuration,
wire format, effect authorization or shutdown deadline change.

The old writer loaded every job twice and issued a claim and latest-transfer
SQL call per file on both passes. The new loader uses one indexed claim batch
and one indexed latest-transfer batch per job, applying the same object,
request-digest, claim, transfer, phase and manifest validations. Latest-attempt
selection keeps the existing primary-key semantics, including empty transfers.
Only one job's materialized records are retained at a time; there is no all-file
cache or cross-startup validated flag.

Writer content and identity reconstruction run together once, before writable
PRAGMAs for existing state. Sequence/relational/foreign-key checks remain.
Current daemon inspection validates schema, SQLite build/settings, integrity,
sequence, relations and all typed records once; its pure visitor validates
manifests, destination binding and legacy handoff before credentials/bootstrap.
Source pairing and retained-root checks remain. The account record and activation
scope reuse the resulting guarded scope instead of opening two new inspections.
No visitor may authorize effects: later records can still be corrupt.

The inspection is closed before bootstrap/writer writes; the independent writer
still validates its own open. The reader-safe guard check is used while an
inspection connection exists, followed by the regular database check after
closure. No raw open/close is introduced alongside a live SQLite connection.
Offline inspection/backup/migration checks remain, including migration-specific
identity checks. Operator actions remain on the writer.

New regressions (execution **pending**): one writer/inspection typed load per
job and zero per-file claim queries, unchanged latest-transfer selection, bad
latest identity and request digest refusal, pure visitor error propagation, and
10K256 final-job/final-claim corruption controls. Existing unsupported schema,
UUID, inspection, backup, migration, TLS root exclusion and readiness tests must
also pass. No test is claimed run merely from source inspection.

The ignored READ_STARTUP test prints the original comparable writer/reader
numbers and a store-only READ_PREFLIGHT duration. A separate ignored API test
builds the same sized disposable settled-cancelled fixture and calls the actual
daemon compatibility preflight; it prints DAEMON_PREFLIGHT and rejects a corrupt
last job. It does not start a service, test READY, exercise admin credentials,
or qualify a real manager. Python3 is used only by this opt-in test fixture.
The opt-in lab timer adds daemon_preflight beside writer_full_validation and
reader_pool_open. Its scope includes compatibility/account-scope derivation,
not credential decoding or source bootstrap. Normal output is unchanged.

Validation here: portable systemd Python tests, trace checks and host SQLite
latest-attempt query smoke/plan checks only. **No Cargo, fmt, clippy or Rust tests
run in this environment.** New Rust inputs require fresh production and
qualification SLES gates and independent review; #139's gated binaries cannot
prove this change. Before numbers are retained in STARTUP-PREFLIGHT-COST.md;
after numbers await the coordinator. No speedup or qualification is claimed.

To keep review bounded, the next separate harness PR will remove the history
deferral and restore authenticated admin HTTPS display polling before the
coordinator reruns full 10K256 on 228/modern. This PR leaves that deferral,
the 1,200-second wait and all unqualified labels intact. Stop-timeout and
TLS/admin-manager queue items B/C are not started by this slice.

## Coordinator results and refusal precedence follow-up

At b6be093 (including the coordinator's plain-prepare correction and fmt),
idle WSL/gate SQLite measurements show writer validation 515.6→57.5 s debug
and 160.7→16.1 s release versus main f8575f4. READ_PREFLIGHT is 76.1/22.1 s
debug/release; DAEMON_PREFLIGHT 74.7/22.5 s; corrupt-final-job refusal 23.5/8.3 s.
These are developer measurements, not manager or SLES qualification. Detailed
scopes and raw values are in STARTUP-PREFLIGHT-COST.md. No new cache feature or
crate is enabled: plain prepare works with the existing rusqlite feature set.

Coordinator reports fmt/clippy OK; mover-store 122, file-mover lib 161 and TLS 35
pass; API 155 pass and one deterministic error-precedence regression. All three
new store tests pass both profiles. The following fix preserves the existing API
expectation, deferring logical manifest/policy errors until pairing/source checks
at their original priority. Typed corruption remains immediate, job order is
explicit and only two error values are retained. The original API test and new
combined-condition API regression must be rerun on this fix; they were not run
in the author environment. No timing/suite result is attributed to the new head.
