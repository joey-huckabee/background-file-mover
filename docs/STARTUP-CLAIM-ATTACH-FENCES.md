# R04-5a C: recovered claim attach custody refusals

Recovered claim attach now treats SourceObjectFenced and SourcePermitMissing like
Ok(false): fence only that job's pending allocation records and continue startup.
Ok(true) continues normally. SQL, corruption, unexpected store errors and fence
persistence failure remain fatal; no error is silently converted to successful
handoff. Receipted allocation facts and source bytes are preserved. Marker
activation and accepted-marker restart remain OFF/incomplete.

The startup qualification control runs real receipted-object recovery/inspection,
then injects either store error at the attach boundary, not a filesystem fault.
It requires READY, the affected job in ReviewRequired with source paths unreleased,
a separate job accepted and committed, then unchanged receipted allocation/claim
facts and original source bytes after shutdown. This tests startup routing;
actual store generation/transaction rollback of these errors is tested separately
in the permit and object-fence store controls. No accepted quarantine projection
is synthesized during startup and no schema validation is bypassed.

The dedicated FILE_MOVER_QUALIFICATION_RECOVERED_CLAIM_REFUSAL selector accepts
object or permit only and is compiled out in production. It cannot alter normal
build behavior. The legacy mover_fs::claim helper is now documented as test-only
because it bypasses executable pre-effect fencing; runtime actors remain on the
journaled supervised path. No marker, DDL, dependency or release gate changes.

Worker checks: qualification startup routing scenario 1/1 (both injected errors,
7.85 seconds); production/qualification workspace all-test-target compile and
Clippy, fmt/diff and both trace checks passed. Production's feature-disabled
return is not counted as scenario coverage. Full suites/SLES remain coordinator
work; no accepted-marker startup or NAS qualification is claimed.

Follow-up: fence reasons are distinct fixed strings: current claim attach
admission refused for Ok(false) (capacity/cancellation/deadline admission),
current claim attach source object fenced, and current claim attach source
permit missing. This changes diagnostic context only, not the per-job/fatal
routing, preservation rules or activation status.
