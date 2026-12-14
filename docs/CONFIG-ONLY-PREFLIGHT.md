# Configuration-only preflight (R09a)

Coordinator authorization 2026-12-13: implement CTL-019/CFG-007 in a small
separate PR; leftover reporting remains R09b. No dependency or operating change.

`file-mover --check-config CONFIG.json` opens only the named configuration,
reads at most 16,385 bytes (16,384 allowed), decodes the same Config type and
calls the same semantic validator as startup. It exits **0** with fixed stdout
`Configuration valid (syntax and options only).` or **1** on an error.

It runs before platform/qualification notices, runtime, notify/lifecycle,
logging, Store/SQLite, instance guard, credential/account loading, socket binding
or workers. It works with absent or corrupt state, absent payload/credential
paths and an occupied listener port. Run as the intended service account:
ingress option validation retains its current non-root-account rules.

Diagnostics have the program prefix and `CONFIG.json:line: message`. JSON syntax
and schema faults retain the decoder's line, but **not** its error text, which
can echo field names/values. Option and file-I/O faults point to line 1 (no false
claim of a precise option span); option messages are existing static validator
messages. Filenames with control characters and malformed command arguments
are rejected separately. No config values, credential contents or file bytes
are printed. CLI output is not a durable log.

This command validates configuration **shape/options only**. It does not prove
paths exist, mounts/permissions/credentials are safe, state is compatible,
enrollment is valid or a port is available. Those existing guarded startup checks
remain mandatory. `--check-state` still performs existing-state inspection under
exclusion and is a separate command. No systemd ExecStartPre or live unit is
installed/changed by this PR.

## Tests and R17 ledger

New actual-executable controls in `tests/support/config_preflight.rs` prove:

- no state open/creation: invalid SQLite bytes/inode unchanged; absent state
  parent stays absent; no guard/worker/control files;
- no credential, logging or listener startup: nonexistent credentials/operator/
  logs/destination stay absent, occupied port accepted, fake NOTIFY_SOCKET gets
  no datagram, enabled logging creates no file;
- semantic/schema/syntax/oversize/missing-file/argument errors fail with bounded
  location diagnostics and no supplied private field/value echo.

L2-CFG-007 remains Partly tested (existing state-check evidence plus new source
and executed loader controls). L2-CTL-019 changes Deviation to **Inspection**, because the
standalone implementation and local execution controls now exist; it is not
promoted to Tested or whole-parent closure. The approved D12 obligation is retained, not waived.
The L1 roll-up and RC-23/R17 remain open. No FR gate closes here.

Coordinator commands, using the usual gate SQLite flags and audited executable:

```sh
cargo test --manifest-path rust/Cargo.toml -p file-mover --test api config_only_ -- --nocapture
cargo clippy --manifest-path rust/Cargo.toml --all-targets -- -D warnings
```

Run fmt and both SLES gate modes as usual. Cargo/fmt/clippy could not run in the
worker environment. The result record below does not promote full-parent/trace closure.

## Shared-loader follow-up

Startup `read_config` and `--check-config` now call one `load_config` helper for
bounded read, decode and semantic validation. A typed internal error preserves
startup's existing diagnostics while letting preflight render only safe category
and location. Its control-character filename refusal and no-resource startup
boundary are unchanged. A paired actual-CLI regression checks both entry points'
size, malformed JSON and option failures and that no state files appear.
Coordinator result: #150 head 31ae989 full API 161/161 (WSL namespace), including loader controls; #151 merged with main also passed full API 161/161, including those controls. No trace promotion is made.
