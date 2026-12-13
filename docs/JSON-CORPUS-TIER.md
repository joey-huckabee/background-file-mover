# R11a: deterministic adversarial JSON tier

This adds a small checked-in [authored corpus](../rust/crates/file-mover/tests/corpus/json/README.md)
and two plain Rust API tests. No dependency, production decoder or configuration
behavior is changed. It is only the corpus tier of R11, not fuzzing or TSan.

Fourteen inputs exercise deep nesting, exact/escaped duplicate keys, huge numeric
values, invalid UTF-8, unpaired surrogate escapes, trailing data, UTF-8/UTF-16 BOMs,
unknown fields and byte-limit refusal. Template cases expand an otherwise valid
fixture object before reaching the decoder; raw invalid bytes stay byte-exact.
The tests compile the files into the binary, so the runner need not locate a
source checkout at runtime.

The producer test runs the real gated executable's `/api/v2/jobs` request/decoder
path, with a valid codec control and a preserved producer file. Normal corpus
bodies are sent in full. For the 65,537-byte case, the real producer codec sees
the complete input and must return TooLarge; HTTP separately rejects its declared
Content-Length without waiting for body bytes. This avoids a socket reset hiding
the response when a client sends an already-refused large body.

Each HTTP read is capped at 4,097 bytes, with 15 s client I/O timeouts and a 30 s
elapsed assertion. Responses must be at most 4,096 bytes, have the expected
400/413 status, the existing fixed producer-error schema/code, null recording ID/
retry hint and false release/retry flags. Neither replies nor captured service
stderr may echo the synthetic canary. The service must stay alive; no private
allocation name or destination may appear. After clean stop, producer bytes,
inode/link/mode/mtime and the empty job ledger are checked. The test never opens
a second writer while the daemon runs. Runtime health/worker guard bookkeeping
is not asserted byte-identical; no accepted job or payload/custody effect is allowed.

The configuration test invokes the real shared `--check-config` loader. A valid
control must pass despite an invalid SQLite sentinel at the configured state path.
Every corpus case must exit 1 within a 30 s subprocess budget, with no stdout and
at most 2,048 bytes of filename/line plus fixed safe error category. Input-valued
Serde text cannot satisfy that assertion. The sentinel bytes/inode and sole-state-
file inventory, source namespace and absent destination must remain unchanged.
A timed-out child is killed and reaped by this test; it never counts as refusal.
These budgets are test limits, not new API deadlines or CPU/RSS guarantees.

Coordinator commands, from `rust` with the usual audited executable/gate environment:

```sh
cargo test -p file-mover --test api json_corpus:: -- --test-threads=1
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
```

Both SLES modes and independent review are required. Worker checks cover corpus
inventory/byte sizes, trace references and whitespace only; Cargo/fmt/clippy and
actual corpus execution are pending here. No successful runtime result is claimed.

R17 / JSON-005 moves from Open to Inspection on the new corpus/test mechanism,
not Tested or requirement closure. Independent third-party conformance and a real
fuzz campaign remain unimplemented/unqualified. ARC-008 TSan/race-detector coverage
also remains open; ordinary Rust tests do not replace it. No RC/FR gate closes.
