# Shared configuration definitions (R10 / CFG-011)

The [generated reference](CONFIGURATION-REFERENCE.md) reads the actual Serde field
inventory and [typed numeric definitions](../rust/crates/file-mover/src/config_options.rs).
Runtime default helpers and primitive validators use those same definitions.
The copy buffer continues to use mover-fs's existing default and page/bounds check;
the generator reads that source rather than creating a second buffer policy.
No option, default, error text, validation order or configuration format is changed.

The generated inventory includes root options, logging, source-space admission,
admin and protected ingress, native transport variants/client identities, bindings
and NFS profile fields. Optional groups stay absent unless configured. It includes
sensitive configuration *field names*, never real credentials or inline passwords.
Boolean/optional omission rules come from Serde; logging's default level comes from
the enum declaration. Numeric scalar limits include the underlying unsigned type
bounds where there is no narrower policy (for example the retry window).

Cross-field/path/identity checks stay explicit in their existing Rust validators:
logging aggregate rotation, source-space age/timeout, mount/binding authorization,
ingress audiences, credentials and protected-scope exclusions. The generated table
links those validators and names these limits; it is not a complete JSON Schema or
an authorization to change them. Error prose is retained for compatibility and is
not regenerated; the generator checks every scalar diagnostic that quotes numeric
bounds (including copy-buffer units) against its shared definition. Logging has a
separate `LOG_TOTAL_BYTES` aggregate cap, independent of the per-file bound. Changes to compound safety policy still need explicit review of
the validator and its explanatory documentation.

The stdlib Python source reader deliberately supports only the current literal
numeric rows and simple Serde field declarations. Unknown syntax, duplicate paths,
unhandled defaults or changed default wiring refuse generation. Boolean omission
defaults outside the Policy default implementation require exactly
`#[serde(default)]`; custom helpers and extra Serde attributes fail closed. It does not run
Rust, evaluate arbitrary expressions or claim to parse arbitrary Rust macros.
The checked-in Markdown is compared byte-for-byte in repository hygiene CI. Regenerate
it with `python3 scripts/config_reference.py --write`; check without `--write`.

Portable verification:

```sh
python3 scripts/config_reference.py
python3 -m unittest discover -s scripts -p test_config_reference.py
```

Coordinator runtime checks (from `rust`, with the normal gate environment):

```sh
cargo test -p file-mover --lib config_options::
cargo test -p file-mover --test api config_only_
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
```

The Serde regression omits numeric options from the example/partial nested objects,
then checks actual serialized defaults against every shared definition. It uses
only placeholder paths and never opens a Store or loads credentials. Boundary
controls cover each scalar's inclusive edges and the representable rejected values.
Existing validator tests remain responsible for compound refusals and error order.
Both SLES modes and coordinator Rust execution are pending; portable generator,
drift, malformed-definition and unsafe-expression controls pass in the worker.

R17: CFG-011 advances from Open to Inspection on source/drift-test evidence, not
Tested or requirement closure. R10's final disposition still needs independent
review and coordinator runtime/gate results. No FR gate or deployment approval changes.
