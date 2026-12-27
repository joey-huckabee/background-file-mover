# Python gate execution mode

Run gate/verification commands with normal Python assertions enabled. Entry
scripts now call the shared gate_python_mode.require_assertions before imports,
argument parsing, configuration or effects (after docstring/future imports).
`python -O`, `python -OO` and an optimizing PYTHONOPTIMIZE environment refuse with
nonzero exit and a fixed message: Refusing optimized Python: gate safety
assertions are required. This check uses an explicit raise, never an assert.
Unset PYTHONOPTIMIZE (or set it to 0) and omit optimization flags for normal runs.

This protects all 53 supported entry scripts, including the top-level NFS tracer
and clock probe programs and the rmtree verification paths. Existing safety and
qualification asserts remain strict; this change does not convert failures to
passes or authorize direct optimized use of internal helper functions. No
filesystem cleanup, VM command or argument handler is reached on refusal.

Standalone helpers copied to lab containers receive the shared guard too:
check-rust-sles copies it with tls_proof_fixture (recording its hash), the reply
relay includes it in its hashed helper set, and external syscall observers copy
it before startup. No new dependency or system installation is needed.

Portable tests probe every entry under -O/-OO with --help, environment-enabled
optimization, verifier sentinel preservation, first-guard ordering, and copied
helper refusal before their other imports. All portable Python tests passed
240/240 on this branch, including four new controls. Normal-mode existing tests
remain unchanged. No VM/Podman/SLES suite was run by the worker; Rust source and
activation are unchanged. No release/trace status closes.
