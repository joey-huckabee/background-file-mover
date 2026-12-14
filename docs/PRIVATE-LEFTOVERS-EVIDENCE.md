# R09b: preserved private-folder leftover reporting

Coordinator work order 2026-12-13. Inspection of main `5acb8286` found CLN-004
reporting already implemented: a kept nonempty private folder is a successful
removal warning, persisted in source-cleanup/deletion state, exposed as
`details.private_leftovers` and list `private_leftovers_count`, rendered under
Needs attention and in job detail. Existing store/manual-deletion tests and
operator instructions exist. This follow-up therefore adds missing **automatic
move-worker propagation and renderer integration controls**, rather than a
second reporting mechanism. No product behavior/deletion authority changes.

## New controls

`automatic_move_cleanup_reports_preserved_extra_files_without_retry_or_data_loss`
uses the actual service. A move is accepted with the destination absent. While
the daemon is stopped, the fixture puts an unknown file in the recorded private
claim folder, and the producer reuses its released original path. After enabling
only the disposable destination, normal delivery verifies/commits and performs
automatic source cleanup. No direct Store is opened while the service runs.

The test requires the held copy to be removed, the unknown bytes/inode/mode/mtime
and folder to remain, the producer's new bytes and committed output to remain,
status to contain only file index/folder warning (not the unknown name), and
successful cleanup counts with no error/retry. Restart retains the warning and
202 replay. After a full stop, discovery has no cleanup retry even at a future
time; history clear forgets linkage without deleting unknown bytes.

The existing Node warning test now executes the entire real `renderDetail`
function with a completed move status carrying the warning. It checks the
Activity notice, excludes the misleading quiet-state text, and uses a DOM stub
that refuses HTML sinks; hostile folder text remains literal. Existing real
Needs attention renderer checks remain. This is executable renderer integration,
not a claim of a real supported-browser/HTTPS end-to-end run.

## R17 ledger and execution

CLN-004 remains **Partly tested**: earlier measured store/manual-deletion evidence
is preserved, Node checks pass locally, and the coordinator ran the new automatic Rust test 3/3 plus the Node checks
at #148 head 7abdf1a. No trace disposition count, L1 parent, RC family or FR gate is
promoted. Real-browser and actual target/NFS cleanup fault qualification remain
separate. This PR is test/docs only, with no dependencies or deployment changes.

Coordinator command (usual gate SQLite flags and audited executable):

```sh
cargo test --manifest-path rust/Cargo.toml -p file-mover --test api automatic_move_cleanup_reports_preserved_extra_files_without_retry_or_data_loss -- --nocapture
node scripts/admin-ui/private-leftovers.test.js
```

Run fmt/clippy and applicable SLES gates; Rust test inputs changed, so old source
archives cannot be relabelled as this test's evidence. Cargo/rustfmt/clippy were
not available here. These local results do not upgrade the trace claim.
