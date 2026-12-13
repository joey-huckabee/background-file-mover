# R11a: deterministic adversarial JSON tier

This adds a small checked-in [authored corpus](../rust/crates/file-mover/tests/corpus/json/README.md)
and two plain Rust API tests. No dependency, production decoder or configuration
behavior is changed. It is only the corpus tier of R11, not fuzzing or TSan.

Fourteen inputs exercise deep nesting, exact/escaped duplicate keys, huge numeric
values, invalid UTF-8, unpaired surrogate escapes, trailing data, UTF-8/UTF-16 BOMs,
unknown fields and byte-limit refusal. Each fault is inserted into an otherwise
valid fixture document. Every case has an accepted positive control with just that
fault removed/replaced, and an exact expected code/category for each decoder.
Field-value byte fixtures preserve their invalid bytes inside the completed object.
The tests compile the files into the binary, so the runner need not locate a
source checkout at runtime.

The producer test runs the real gated executable's `/api/v2/jobs` request/decoder
path, with a positive real-codec control **for every case** and a preserved producer
file. Positive producer controls are decoded, not submitted as state-changing HTTP
requests; all negative cases pass through the actual HTTP handler. Normal corpus
bodies are sent in full. For the oversize case (65,537-byte template plus expanded fields), the producer codec sees
the complete input and must return TooLarge; HTTP separately rejects its declared
Content-Length without waiting for body bytes. This avoids a socket reset hiding
the response when a client sends an already-refused large body.

Each HTTP read is capped at 4,097 bytes, with 15 s client I/O timeouts and a 30 s
elapsed assertion. Responses must be at most 4,096 bytes, have the expected
400/413 status, the exact case-specific producer code and fixed error schema, null recording ID/
retry hint and false release/retry flags. Neither replies nor captured service
stderr may echo the synthetic canary. The service must stay alive; no private
allocation name or destination may appear. After clean stop, producer bytes,
inode/link/mode/mtime and the empty job ledger are checked. The test never opens
a second writer while the daemon runs. Runtime health/worker guard bookkeeping
is not asserted byte-identical; no accepted job or payload/custody effect is allowed.

The configuration test invokes the real shared `--check-config` loader. A valid
control must pass despite an invalid SQLite sentinel at the configured state path.
Each per-case positive control must pass this same command. Each negative case must exit 1 within a 30 s subprocess budget, with no stdout and
at most 2,048 bytes of filename/line plus its exact expected safe error category. Input-valued
Serde text cannot satisfy that assertion. The sentinel bytes/inode and sole-state-
file inventory, source namespace and absent destination must remain unchanged.
A timed-out child is killed and reaped by this test; it never counts as refusal.
These budgets are test limits, not new API deadlines or CPU/RSS guarantees.

## Fault-specific expectations and limits

| Cases | Producer error code | Config diagnostic category |
| --- | --- | --- |
| deep-array, deep-object | invalid_json (UniqueValue recursion bound) | invalid configuration schema (immediate string-type refusal) |
| duplicate-known, duplicate-escaped | invalid_json (duplicate object keys) | invalid configuration schema (duplicate typed field) |
| huge-integer | invalid_submission (canonical decimal string exceeds u64) | invalid configuration schema (retention integer exceeds u64) |
| huge-exponent | invalid_submission (noncanonical expected-size string) | invalid configuration JSON (nonrepresentable numeric exponent) |
| invalid-utf8, surrogate-high, surrogate-low | invalid_json | invalid configuration JSON |
| trailing-data, bom-utf8, bom-utf16 | invalid_json | invalid configuration JSON |
| unknown-field | invalid_submission | invalid configuration schema |
| oversize | request_too_large / HTTP 413 | configuration exceeds 16384 bytes |

All non-oversize producer cases require HTTP 400. No broad accepted error-code
set or arbitrary schema refusal satisfies these assertions. The typed config
path cannot traverse the depth payload: it expects generator_id to be a string
and refuses its initial array/object token. This is **not config recursion-depth
coverage**, nor a deny_unknown_fields depth test. Producer wire numbers are
canonical decimal strings; its numeric cases prove that contract's range/grammar,
not acceptance of small JSON-number literals. Config uses an actual numeric field
and tests JSON numeric decoding. Keeping these distinctions explicit avoids
crediting one decoder's early refusal as another parser's exercised fault.

Coordinator commands, from `rust` with the usual audited executable/gate environment:

```sh
cargo test -p file-mover --test api json_corpus:: -- --test-threads=1
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
```

The coordinator ran the prior broad-refusal tests at 2ab2efcf twice (2/2 each).
That baseline did not validate the fault-specific categories and per-case
controls. At 34aae9c7 the coordinator ran `cargo fmt --check` and clippy
(`-D warnings`) clean, and both corpus tests passed twice (2/2 each) in the WSL
test namespace, covering the exact expectations and positive controls.

These are local results, not SLES qualification; CI runs both SLES modes.
Independent review approved the fault isolation and exact expectations.

R17 / JSON-005 moves from Open to Inspection on the new corpus/test mechanism,
not Tested or requirement closure. Independent third-party conformance and a real
fuzz campaign remain unimplemented/unqualified. ARC-008 TSan/race-detector coverage
also remains open; ordinary Rust tests do not replace it. No RC/FR gate closes.
