//! Claim orchestration stays in parent; observation/allocation/rename in children.
use mover_core::{ClaimIntent, ObjectIdentity};
use mover_fs::{ClaimError, LocalClaimLock};
use mover_store::{Accepted, Store, StoreError};
use serde::{Deserialize, Serialize};
use std::{
    io::{Read, Write},
    os::{fd::AsFd, unix::net::UnixStream},
    sync::atomic::AtomicBool,
    time::Duration,
};
mod allocation;
const LIMIT: usize = 32768;
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ClaimWire {
    job_id: i64,
    file_index: usize,
    root_path: String,
    source_name: String,
    private_name: String,
    objects: [String; 4],
}
impl ClaimWire {
    fn new(c: &ClaimIntent) -> Self {
        Self {
            job_id: c.job_id,
            file_index: c.file_index,
            root_path: c.root_path.clone(),
            source_name: c.source_name.clone(),
            private_name: c.private_name.clone(),
            objects: [&c.root, &c.parent, &c.area, &c.source].map(ObjectIdentity::encode),
        }
    }
    fn decode(self) -> Result<ClaimIntent, ClaimError> {
        if self.job_id <= 0
            || self.file_index >= 256
            || self.private_name != format!("{}-{}", self.job_id, self.file_index)
        {
            return Err(ClaimError::Blocked("invalid claim assignment"));
        }
        mover_core::FileSpec::new(&self.source_name, None)
            .map_err(|_| ClaimError::Blocked("invalid claim path"))?;
        let objects = self
            .objects
            .iter()
            .map(|s| ObjectIdentity::decode(s).ok_or(ClaimError::Blocked("invalid claim identity")))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(ClaimIntent {
            job_id: self.job_id,
            file_index: self.file_index,
            root_path: self.root_path,
            source_name: self.source_name,
            private_name: self.private_name,
            root: objects[0].clone(),
            parent: objects[1].clone(),
            area: objects[2].clone(),
            source: objects[3].clone(),
        })
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
enum Assignment {
    Observe {
        version: u32,
        job_id: i64,
        file_index: usize,
        root_path: String,
        source_name: String,
        expected_size: Option<u64>,
    },
    Allocate {
        version: u32,
        allocation: allocation::Wire,
    },
    Apply {
        version: u32,
        claim: ClaimWire,
    },
    Validate {
        version: u32,
        claim: ClaimWire,
    },
    /// Delete the retained private copy of a completed claim (admin action).
    Discard {
        version: u32,
        claim: ClaimWire,
    },
    /// Only a durably Retiring, receipted empty allocation can be removed.
    Release {
        version: u32,
        allocation: allocation::Wire,
    },
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    assignment: Assignment,
    source_authorization: Option<mover_fs::SourceAuthorization>,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Failure {
    MissingSource,
    ExpectedSizeMismatch,
    ObservationChanged,
    Blocked,
}
fn no_leftovers(value: &bool) -> bool {
    !*value
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    version: u32,
    claim: Option<ClaimWire>,
    error: Option<Failure>,
    diagnostic: Option<String>,
    #[serde(default, skip_serializing_if = "no_leftovers")]
    private_leftovers: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    directory_modes: Option<[u32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    allocation_receipt: Option<String>,
    #[serde(default, skip_serializing_if = "no_leftovers")]
    no_allocation_created: bool,
}
fn request(
    assignment: &Assignment,
    guard: &LocalClaimLock,
    stop: &AtomicBool,
) -> Result<ClaimIntent, ClaimError> {
    request_diagnosed(assignment, guard, stop, &mut None)
}
thread_local! {
    /// Claim-worker children started on this thread. A retry pass asserts its
    /// budget with it, so the delivery thread's confirmed source deletions
    /// never count against the claim thread's pass.
    pub(crate) static CHILD_OPS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}
/// As `request`, also returning the child's validated diagnostic on failure.
fn request_diagnosed(
    assignment: &Assignment,
    guard: &LocalClaimLock,
    stop: &AtomicBool,
    diagnostic: &mut Option<String>,
) -> Result<ClaimIntent, ClaimError> {
    request_reported(assignment, guard, stop, diagnostic, &mut false, &mut None)
}
fn request_reported(
    assignment: &Assignment,
    guard: &LocalClaimLock,
    stop: &AtomicBool,
    diagnostic: &mut Option<String>,
    leftovers: &mut bool,
    directory_modes: &mut Option<[u32; 3]>,
) -> Result<ClaimIntent, ClaimError> {
    let bytes = exchange_request(assignment, guard, stop)?;
    decode_receipt_with_modes(
        &bytes,
        diagnostic,
        matches!(assignment, Assignment::Discard { .. }),
        leftovers,
        matches!(assignment, Assignment::Observe { .. }),
        directory_modes,
        matches!(assignment, Assignment::Allocate { .. }),
    )
}
fn exchange_request(
    assignment: &Assignment,
    guard: &LocalClaimLock,
    stop: &AtomicBool,
) -> Result<Vec<u8>, ClaimError> {
    let bytes = serde_json::to_vec(&Request {
        assignment: assignment.clone(),
        source_authorization: guard.source_authorization().cloned(),
    })
    .map_err(|_| ClaimError::Blocked("claim assignment encoding"))?;
    if bytes.len() > LIMIT {
        return Err(ClaimError::Blocked("claim assignment too large"));
    }
    CHILD_OPS.with(|n| n.set(n.get() + 1));
    super::payload::exchange(
        &bytes,
        "--internal-claim-worker",
        guard,
        guard,
        stop,
        LIMIT as u64,
    )
    .map_err(|_| ClaimError::OutcomeUncertain)
}
#[cfg(test)]
fn decode_receipt(bytes: &[u8]) -> Result<ClaimIntent, ClaimError> {
    decode_receipt_diagnosed(bytes, &mut None)
}
#[cfg(test)]
fn decode_receipt_diagnosed(
    bytes: &[u8],
    diagnostic: &mut Option<String>,
) -> Result<ClaimIntent, ClaimError> {
    decode_receipt_reported(bytes, diagnostic, false, &mut false)
}
#[cfg(test)]
fn decode_receipt_reported(
    bytes: &[u8],
    diagnostic: &mut Option<String>,
    allow_leftovers: bool,
    leftovers: &mut bool,
) -> Result<ClaimIntent, ClaimError> {
    decode_receipt_with_modes(
        bytes,
        diagnostic,
        allow_leftovers,
        leftovers,
        false,
        &mut None,
        false,
    )
}
fn decode_receipt_with_modes(
    bytes: &[u8],
    diagnostic: &mut Option<String>,
    allow_leftovers: bool,
    leftovers: &mut bool,
    observing: bool,
    directory_modes: &mut Option<[u32; 3]>,
    allocating: bool,
) -> Result<ClaimIntent, ClaimError> {
    let reply: Receipt = serde_json::from_slice(bytes).map_err(|_| ClaimError::OutcomeUncertain)?;
    if reply.no_allocation_created
        && (!allocating
            || reply.error.is_none()
            || reply.claim.is_some()
            || reply.allocation_receipt.is_some())
    {
        return Err(ClaimError::OutcomeUncertain);
    }
    if reply.allocation_receipt.is_some()
        && (!allocating || reply.error.is_some() || reply.claim.is_none())
    {
        return Err(ClaimError::OutcomeUncertain);
    }
    if allocating && reply.error.is_none() && reply.allocation_receipt.is_none() {
        return Err(ClaimError::OutcomeUncertain);
    }
    if matches!(&reply.error, Some(Failure::ObservationChanged)) && !allocating {
        return Err(ClaimError::OutcomeUncertain);
    }
    if let Some(modes) = reply.directory_modes {
        if !observing
            || reply.error.is_some()
            || reply.claim.is_none()
            || reply.diagnostic.is_some()
            || modes.iter().any(|m| *m > 0o7777)
        {
            return Err(ClaimError::OutcomeUncertain);
        }
    } else if observing && reply.error.is_none() {
        return Err(ClaimError::OutcomeUncertain);
    }
    *directory_modes = reply.directory_modes;
    if reply.version != 1
        || (reply.private_leftovers
            && (!allow_leftovers
                || reply.error.is_some()
                || reply.claim.is_none()
                || reply.diagnostic.is_some()))
    {
        return Err(ClaimError::OutcomeUncertain);
    }
    if let Some(detail) = &reply.diagnostic {
        if reply.error.is_none() || reply.claim.is_some() || !super::diagnostic::valid(detail) {
            return Err(ClaimError::OutcomeUncertain);
        }
        crate::logging::diagnostic_line!(
            Warn,
            "claim_worker_refused",
            None,
            None,
            crate::logging::Detail::from_diagnostic(detail),
            eprintln!("Claim worker: {detail}")
        );
        *diagnostic = Some(detail.clone());
    }
    *leftovers = reply.private_leftovers;
    match (reply.claim, reply.error) {
        (Some(c), None) => c.decode().map_err(|_| ClaimError::OutcomeUncertain),
        (None, Some(Failure::MissingSource)) => Err(ClaimError::MissingSource),
        (None, Some(Failure::ExpectedSizeMismatch)) => Err(ClaimError::ExpectedSizeMismatch),
        (None, Some(Failure::ObservationChanged)) => Err(ClaimError::ObservationChanged),
        (None, Some(Failure::Blocked)) => Err(ClaimError::Blocked("claim operation blocked")),
        _ => Err(ClaimError::OutcomeUncertain),
    }
}
/// Claim one file. A filesystem failure (a worker diagnostic or an I/O error)
/// also records the job's problem for the dashboard. Policy refusals returned
/// to the sender (missing file, size mismatch, scope/custody refusals) do not
/// change job state.
pub(crate) fn claim(
    store: &Store,
    guard: &LocalClaimLock,
    stop: &AtomicBool,
    job_id: i64,
    index: usize,
    check_expected_sizes: bool,
) -> Result<Accepted, ClaimError> {
    let mut diagnostic = None;
    let result = claim_file(
        store,
        guard,
        stop,
        job_id,
        index,
        check_expected_sizes,
        &mut diagnostic,
        None,
    );
    if let Err(error) = &result
        && filesystem_failure(error, diagnostic.as_deref())
        && !stop.load(std::sync::atomic::Ordering::Relaxed)
    {
        let text = diagnostic.unwrap_or_else(|| super::diagnostic::describe(error));
        if let Err(e) = store.record_problem(
            job_id,
            mover_store::ProblemStage::Claim,
            &text,
            Some(index),
            crate::now(),
        ) {
            crate::logging::diagnostic_line!(
                Error,
                "claim_problem_persist_failed",
                Some(job_id),
                None,
                Some(crate::logging::Detail::error(&e)),
                eprintln!("Claim {job_id} problem record failed: {e}")
            );
        }
    }
    result
}

/// True only for storage failures worth showing as a job problem. Typed policy
/// refusals never qualify; a child refusal (`blocked: ...`) carries no OS error,
/// while a child storage failure reports `errno=`/`kind=` in its diagnostic.
fn filesystem_failure(error: &ClaimError, diagnostic: Option<&str>) -> bool {
    match error {
        ClaimError::MissingSource | ClaimError::ExpectedSizeMismatch => false,
        ClaimError::Io(_) | ClaimError::Operation(..) => true,
        _ => diagnostic.is_some_and(|d| d.contains("errno=") || d.contains(" kind=")),
    }
}

#[allow(clippy::too_many_arguments)]
/// Timer retry preconditions for a **new** claim (none for recovery of an
/// existing intent): the claim's own observation must be exactly the stable
/// identity, and admission (not blocked, deadline not passed, no cancellation
/// requested) is checked before Allocate and again atomically in `begin_claim`.
pub(crate) struct RetryGate {
    pub(crate) stable: mover_core::ObjectIdentity,
}
/// Same object, unchanged: device, inode, owner, size, mtime and link count.
pub(crate) fn same_observation(
    a: &mover_core::ObjectIdentity,
    b: &mover_core::ObjectIdentity,
) -> bool {
    a.same_object_observation(b)
        && a.device == b.device
        && a.inode == b.inode
        && a.uid == b.uid
        && a.size == b.size
        && a.modified_seconds == b.modified_seconds
        && a.modified_nanos == b.modified_nanos
        && a.links == b.links
}
/// The `Observe` assignment a claim of this file would send.
fn observe_assignment(
    job: &Accepted,
    job_id: i64,
    index: usize,
    check_sizes: bool,
) -> Result<(Assignment, String), ClaimError> {
    let file = job
        .recording
        .submission()
        .files()
        .get(index)
        .ok_or(ClaimError::Blocked("unknown file"))?;
    let name = if job.context.source_relative_directory.is_empty() {
        file.relative_path().to_owned()
    } else {
        format!(
            "{}/{}",
            job.context.source_relative_directory,
            file.relative_path()
        )
    };
    Ok((
        Assignment::Observe {
            version: 1,
            job_id,
            file_index: index,
            root_path: job.context.source_root_path.clone(),
            source_name: name.clone(),
            expected_size: if check_sizes {
                file.expected_size()
            } else {
                None
            },
        },
        name,
    ))
}
/// Observe one unclaimed file without any effect (timer retry): its identity,
/// or None when absent. Same assignment, custody and size rule as a claim.
pub(crate) fn observe(
    store: &Store,
    guard: &LocalClaimLock,
    stop: &AtomicBool,
    job_id: i64,
    index: usize,
    check_expected_sizes: bool,
) -> Result<Option<mover_core::ObjectIdentity>, ClaimError> {
    let job = store
        .get(job_id)?
        .ok_or(ClaimError::Blocked("unknown job"))?;
    if !guard.matches_path(&job.context.source_root_path) {
        return Err(ClaimError::Blocked("source scope changed"));
    }
    let check_sizes = job.recording.submission().producer().is_none() || check_expected_sizes;
    let (assignment, name) = observe_assignment(&job, job_id, index, check_sizes)?;
    match request(&assignment, guard, stop) {
        Ok(observed) => {
            if observed.job_id != job_id
                || observed.file_index != index
                || observed.source_name != name
            {
                return Err(ClaimError::Blocked("observation receipt mismatch"));
            }
            Ok(Some(observed.source))
        }
        Err(ClaimError::MissingSource) => Ok(None),
        Err(e) => Err(e),
    }
}
/// A timer-retry claim: like `claim`, with the stability and admission
/// preconditions for a new claim. Ok(None) = refused by a precondition
/// (changed file, deadline, block or cancellation): nothing was recorded.
pub(crate) fn claim_stable(
    store: &Store,
    guard: &LocalClaimLock,
    stop: &AtomicBool,
    job_id: i64,
    index: usize,
    check_expected_sizes: bool,
    gate: &RetryGate,
) -> Result<Option<Accepted>, ClaimError> {
    let mut diagnostic = None;
    let mut refused = false;
    let result = claim_file(
        store,
        guard,
        stop,
        job_id,
        index,
        check_expected_sizes,
        &mut diagnostic,
        Some((gate, &mut refused)),
    );
    if refused {
        return Ok(None);
    }
    let result = stable_claim_result(result);
    if let Err(error) = &result
        && filesystem_failure(error, diagnostic.as_deref())
        && !stop.load(std::sync::atomic::Ordering::Relaxed)
    {
        let text = diagnostic.unwrap_or_else(|| super::diagnostic::describe(error));
        if let Err(e) = store.record_problem(
            job_id,
            mover_store::ProblemStage::Claim,
            &text,
            Some(index),
            crate::now(),
        ) {
            crate::logging::diagnostic_line!(
                Error,
                "claim_problem_persist_failed",
                Some(job_id),
                None,
                Some(crate::logging::Detail::error(&e)),
                eprintln!("Claim {job_id} problem record failed: {e}")
            );
        }
    }
    result
}
// Cancellation can race the timer's precheck/prepare/attach. It remains a
// lifecycle refusal, not a missing_retry_failed warning. Allocation uncertainty
// still returns its own error; only an actual Cancelled result is normalized.
fn stable_claim_result(
    result: Result<Accepted, ClaimError>,
) -> Result<Option<Accepted>, ClaimError> {
    match result {
        Err(ClaimError::Store(mover_store::StoreError::Cancelled)) => Ok(None),
        other => other.map(Some),
    }
}
#[allow(clippy::too_many_arguments)]
fn claim_file(
    store: &Store,
    guard: &LocalClaimLock,
    stop: &AtomicBool,
    job_id: i64,
    index: usize,
    check_expected_sizes: bool,
    diagnostic: &mut Option<String>,
    mut gate: Option<(&RetryGate, &mut bool)>,
) -> Result<Accepted, ClaimError> {
    let state = store
        .claim_start_state(job_id, index)?
        .ok_or(ClaimError::Blocked("unknown job"))?;
    let job = state.job;
    if !guard.matches_path(&job.context.source_root_path) {
        return Err(ClaimError::Blocked("source scope changed"));
    }
    let check_sizes = job.recording.submission().producer().is_none() || check_expected_sizes;
    if check_sizes
        && let Some((intent, done)) = state.claim.as_ref()
        && job.recording.submission().files()[index]
            .expected_size()
            .is_some_and(|n| n != intent.source.size)
    {
        return Err(if *done {
            ClaimError::ExpectedSizeMismatch
        } else {
            ClaimError::Blocked("unfinished claim requires reconciliation")
        });
    }
    let allocated_now = state.claim.is_none();
    let intent = match state.claim {
        Some((_, true)) => return Ok(job), // Never reopen a producer's reused path.
        Some((intent, false)) => intent,
        None => {
            if state.allocation_exists {
                return Err(ClaimError::Blocked(
                    "allocation outcome fenced; preserve objects",
                ));
            }
            let file = job
                .recording
                .submission()
                .files()
                .get(index)
                .ok_or(ClaimError::Blocked("unknown file"))?;
            let (assignment, name) = observe_assignment(&job, job_id, index, check_sizes)?;
            let mut directory_modes = None;
            let observed = request_reported(
                &assignment,
                guard,
                stop,
                diagnostic,
                &mut false,
                &mut directory_modes,
            )?;
            let directory_modes = directory_modes.ok_or(ClaimError::OutcomeUncertain)?;
            // Timer retry: exactly the stable identity, and fresh admission
            // before anything is allocated.
            if let Some((g, refused)) = gate.as_mut()
                && !same_observation(&observed.source, &g.stable)
            {
                **refused = true;
                return Err(ClaimError::Blocked("retry claim not admitted"));
            }
            if observed.job_id != job_id
                || observed.file_index != index
                || observed.root_path != job.context.source_root_path
                || observed.source_name != name
                || (check_sizes
                    && file
                        .expected_size()
                        .is_some_and(|n| n != observed.source.size))
            {
                return Err(ClaimError::Blocked("observation receipt mismatch"));
            }
            match allocation::allocate(
                store,
                guard,
                stop,
                &job,
                &observed,
                directory_modes,
                check_sizes,
                gate.is_some(),
                diagnostic,
            )? {
                Some(allocated) => allocated,
                None => {
                    if let Some((_, refused)) = gate.as_mut() {
                        **refused = true;
                    }
                    return Err(ClaimError::Blocked("claim not admitted"));
                }
            }
        }
    };
    // Fresh allocation returned only after the exact normal intent committed.
    // Existing unfinished intents retain their original fresh recheck.
    if !allocated_now && store.claim_intent(job_id, index)? != Some((intent.clone(), false)) {
        return Err(ClaimError::Blocked(
            "matching unfinished claim intent required",
        ));
    }
    let applied = request_diagnosed(
        &Assignment::Apply {
            version: 1,
            claim: ClaimWire::new(&intent),
        },
        guard,
        stop,
        diagnostic,
    )?;
    if applied != intent {
        return Err(ClaimError::Blocked("applied claim receipt mismatch"));
    }
    Ok(store.finish_claim(&intent)?)
}
pub fn worker() -> Result<(), Box<dyn std::error::Error>> {
    let mut channel = UnixStream::from(std::io::stderr().as_fd().try_clone_to_owned()?);
    channel.set_read_timeout(Some(Duration::from_secs(3)))?;
    let instance = mover_fs::InstanceGuard::receive(&mut channel)?;
    channel.set_write_timeout(Some(Duration::from_secs(3)))?;
    let mut bytes = Vec::new();
    (&mut channel)
        .take(LIMIT as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > LIMIT {
        return Err("claim assignment too large".into());
    }
    let request: Request = serde_json::from_slice(&bytes)?;
    let assignment = request.assignment;
    let (version, path) = match &assignment {
        Assignment::Observe {
            version, root_path, ..
        } => (*version, root_path.clone()),
        Assignment::Allocate {
            version,
            allocation,
        }
        | Assignment::Release {
            version,
            allocation,
        } => (*version, allocation.root_path()?),
        Assignment::Apply { version, claim }
        | Assignment::Validate { version, claim }
        | Assignment::Discard { version, claim } => (*version, claim.root_path.clone()),
    };
    if version != 1 {
        return Err("invalid claim protocol version".into());
    }
    let operation = match &assignment {
        Assignment::Observe { .. } => "observe",
        Assignment::Allocate { .. } => "allocate",
        Assignment::Apply { .. } => "apply",
        Assignment::Validate { .. } => "validate",
        Assignment::Discard { .. } => "discard",
        Assignment::Release { .. } => "release",
    };
    let mut boundary = "custody_before";
    let mut private_leftovers = false;
    let mut directory_modes = None;
    let mut allocation_receipt = None;
    let mut no_allocation_created = matches!(&assignment, Assignment::Allocate { .. });
    let result: Result<ClaimIntent, ClaimError> = (|| {
        mover_fs::validate_worker_source(&path, request.source_authorization.as_ref())?;
        mover_fs::validate_payload_locks(&path, &path)?;
        boundary = operation;
        let result = match assignment {
            Assignment::Observe {
                job_id,
                file_index,
                root_path,
                source_name,
                expected_size,
                ..
            } => {
                let observation = mover_fs::observe_claim(
                    job_id,
                    file_index,
                    &root_path,
                    &source_name,
                    expected_size,
                )?;
                directory_modes = Some(observation.directory_modes);
                Ok(observation.intent)
            }
            Assignment::Allocate { allocation, .. } => {
                let record =
                    allocation.decode(request.source_authorization.as_ref(), &instance, false)?;
                let (claim, mode) = mover_fs::allocate_claim_reported(
                    &mover_fs::ClaimObservation {
                        intent: record.intent()?,
                        directory_modes: record.observation.directory_modes,
                    },
                    &mut no_allocation_created,
                )?;
                let receipt = mover_store::allocations::AllocationReceipt {
                    allocation_id: record.id,
                    descriptor_sha256: mover_store::allocations::allocation_digest(
                        &record.authorization,
                        &record.observation,
                    )?,
                    object: claim.area.clone(),
                    mode,
                    synced: true,
                };
                allocation_receipt = Some(receipt.encode()?);
                Ok(claim)
            }
            Assignment::Apply { claim, .. } => claim.decode().and_then(|c| {
                mover_fs::apply_claim_effect(&c)?;
                Ok(c)
            }),
            Assignment::Validate { claim, .. } => claim.decode().and_then(|c| {
                mover_fs::validate_claimed_object(&c)?;
                Ok(c)
            }),
            Assignment::Release { allocation, .. } => {
                let record =
                    allocation.decode(request.source_authorization.as_ref(), &instance, true)?;
                let claim = record.intent()?;
                if mover_fs::release_claim_allocation_observed(
                    &claim,
                    &record.observation.namespace,
                    record.observation.directory_modes,
                )? {
                    Ok(claim)
                } else {
                    Err(ClaimError::Blocked("allocation not empty; kept"))
                }
            }
            // Removed now or already absent: either way no retained copy remains.
            Assignment::Discard { claim, .. } => claim.decode().and_then(|c| {
                private_leftovers = mover_fs::discard_retained_source_report(&c)?.1;
                Ok(c)
            }),
        };
        let c = result?;
        boundary = "custody_after";
        mover_fs::validate_worker_source(&path, request.source_authorization.as_ref())?;
        mover_fs::validate_payload_locks(&path, &path)?;
        Ok(c)
    })();
    let reply = match result {
        Ok(c) => Receipt {
            no_allocation_created: false,
            allocation_receipt,
            private_leftovers,
            directory_modes,
            version: 1,
            claim: Some(ClaimWire::new(&c)),
            error: None,
            diagnostic: None,
        },
        Err(e) => Receipt {
            no_allocation_created,
            allocation_receipt: None,
            private_leftovers: false,
            directory_modes: None,
            version: 1,
            claim: None,
            diagnostic: Some(
                format!("{boundary}: {}", super::diagnostic::describe(&e))
                    .chars()
                    .take(240)
                    .collect(),
            ),
            error: Some(match e {
                ClaimError::MissingSource => Failure::MissingSource,
                ClaimError::ExpectedSizeMismatch => Failure::ExpectedSizeMismatch,
                ClaimError::ObservationChanged => Failure::ObservationChanged,
                _ => Failure::Blocked,
            }),
        },
    };
    let bytes = serde_json::to_vec(&reply)?;
    if bytes.len() > LIMIT {
        return Err("claim receipt too large".into());
    }
    channel.write_all(&bytes)?;
    Ok(())
}
/// Validate one completed claim's custody (one child call; nothing for a
/// copy whose custody a confirmed deletion or move-mode cleanup released).
pub(crate) fn validate_one(
    store: &Store,
    guard: &LocalClaimLock,
    stop: &AtomicBool,
    id: i64,
    index: usize,
) -> Result<bool, ClaimError> {
    match store.claim_intent(id, index)? {
        Some((_, true)) if store.retained_copy_released(id, index)? => Ok(false),
        Some((intent, true)) => {
            if !guard.matches_path(&intent.root_path) {
                return Err(ClaimError::Blocked("source scope changed"));
            }
            let reply = match request(
                &Assignment::Validate {
                    version: 1,
                    claim: ClaimWire::new(&intent),
                },
                guard,
                stop,
            ) {
                Ok(reply) => reply,
                Err(_) if store.retained_copy_released(id, index)? => return Ok(true),
                Err(e) => return Err(e),
            };
            if reply != intent {
                return Err(ClaimError::Blocked("handoff validation receipt mismatch"));
            }
            Ok(true)
        }
        _ => Ok(false),
    }
}
pub(crate) fn validate_existing(
    store: &Store,
    guard: &LocalClaimLock,
    stop: &AtomicBool,
    id: i64,
    complete: bool,
) -> Result<(), ClaimError> {
    let job = store.get(id)?.ok_or(ClaimError::Blocked("missing job"))?;
    for index in 0..job.recording.submission().files().len() {
        match store.claim_intent(id, index)? {
            // A confirmed deletion gave up this copy's custody evidence (it may be
            // mid-removal, gone, or uncertain after a failure): nothing to check.
            Some((_, true)) if store.retained_copy_released(id, index)? => {}
            Some((intent, true)) => {
                if !guard.matches_path(&intent.root_path) {
                    return Err(ClaimError::Blocked("source scope changed"));
                }
                mover_fs::qualification_pause("replay_validate")?;
                let reply = match request(
                    &Assignment::Validate {
                        version: 1,
                        claim: ClaimWire::new(&intent),
                    },
                    guard,
                    stop,
                ) {
                    Ok(reply) => reply,
                    // A confirmed deletion may have targeted (and removed) the
                    // copy after the check above: custody was given up, not lost.
                    Err(_) if store.retained_copy_released(id, index)? => continue,
                    Err(e) => return Err(e),
                };
                if reply != intent {
                    return Err(ClaimError::Blocked("handoff validation receipt mismatch"));
                }
            }
            _ if complete => return Err(ClaimError::Blocked("incomplete handoff")),
            _ => (),
        }
    }
    Ok(())
}
fn discard_store_reason(error: &StoreError) -> &'static str {
    match error {
        StoreError::Quarantined => "job_quarantined",
        _ => "store_error",
    }
}

/// Delete one retained source copy through the supervised worker. Ok when no
/// retained copy remains; Err carries the worker's bounded diagnostic.
pub(crate) fn discard(
    store: &Store,
    guard: &LocalClaimLock,
    stop: &AtomicBool,
    job_id: i64,
    index: usize,
) -> Result<bool, String> {
    let describe = |e: &ClaimError| super::diagnostic::describe(e);
    let (intent, done) = match store.retained_deletion_claim(job_id, index) {
        Ok(Some(c)) => c,
        Ok(None) => return Err("blocked: missing claim".into()),
        Err(error) => return Err(discard_store_reason(&error).into()),
    };
    if !done || !guard.matches_path(&intent.root_path) {
        return Err("blocked: retained copy not in this source scope".into());
    }
    let mut diagnostic = None;
    let mut leftovers = false;
    match request_reported(
        &Assignment::Discard {
            version: 1,
            claim: ClaimWire::new(&intent),
        },
        guard,
        stop,
        &mut diagnostic,
        &mut leftovers,
        &mut None,
    ) {
        Ok(reply) if reply == intent => Ok(leftovers),
        Ok(_) => Err("blocked: claim receipt changed".into()),
        Err(e) => Err(diagnostic.unwrap_or_else(|| describe(&e))),
    }
}

pub(crate) fn validate_handoff(
    store: &Store,
    guard: &LocalClaimLock,
    stop: &AtomicBool,
    id: i64,
) -> Result<(), ClaimError> {
    validate_existing(store, guard, stop, id, true)
}

#[cfg(test)]
mod tests {
    #[test]
    fn discard_quarantine_reason_is_distinct_from_a_storage_failure() {
        assert_eq!(
            super::discard_store_reason(&super::StoreError::Quarantined),
            "job_quarantined"
        );
        assert_eq!(
            super::discard_store_reason(&super::StoreError::CorruptState),
            "store_error"
        );
    }
    #[test]
    fn cancelled_timer_claim_is_silent_but_capacity_and_uncertainty_still_fail() {
        use mover_store::StoreError;
        // The caller's Ok(None) arm is silent; Err invokes missing_retry_failed.
        assert!(
            stable_claim_result(Err(ClaimError::Store(StoreError::Cancelled)))
                .unwrap()
                .is_none()
        );
        assert!(matches!(
            stable_claim_result(Err(ClaimError::Store(StoreError::AdmissionFull))),
            Err(ClaimError::Store(StoreError::AdmissionFull))
        ));
        assert!(matches!(
            stable_claim_result(Err(ClaimError::Store(
                StoreError::AllocationRecoveryRequired
            ))),
            Err(ClaimError::Store(StoreError::AllocationRecoveryRequired))
        ));
        assert!(matches!(
            stable_claim_result(Err(ClaimError::OutcomeUncertain)),
            Err(ClaimError::OutcomeUncertain)
        ));
    }
    #[test]
    fn only_storage_failures_become_job_problems() {
        use super::filesystem_failure as f;
        let blocked = ClaimError::Blocked("claim operation blocked");
        // Child storage failures carry an OS error.
        assert!(f(
            &blocked,
            Some("observe: payload_source_read errno=13; inspect storage")
        ));
        assert!(f(
            &blocked,
            Some("relocate: relocate.rename_noreplace errno=1")
        ));
        assert!(f(
            &blocked,
            Some("copy: payload_copy_write kind=other; inspect storage")
        ));
        // Policy refusals never do, whatever the diagnostic says.
        assert!(!f(
            &ClaimError::MissingSource,
            Some("observe: missing_source errno=2")
        ));
        assert!(!f(
            &ClaimError::ExpectedSizeMismatch,
            Some("observe: expected_size_mismatch")
        ));
        assert!(!f(
            &blocked,
            Some("custody_after: blocked: custody changed")
        ));
        assert!(!f(&blocked, Some("observe: blocked: path refused")));
        assert!(!f(&blocked, None));
    }
    use super::*;
    #[test]
    fn leftover_receipt_cannot_turn_a_failure_or_non_discard_into_success() {
        let bytes = br#"{"version":1,"claim":null,"error":"blocked","diagnostic":null,"private_leftovers":true}"#;
        for allowed in [false, true] {
            let mut warning = false;
            assert!(matches!(
                decode_receipt_reported(bytes, &mut None, allowed, &mut warning),
                Err(ClaimError::OutcomeUncertain)
            ));
            assert!(!warning);
        }
    }
    #[test]
    fn observation_change_is_scoped_to_allocate_and_does_not_record_a_storage_problem() {
        let bytes = br#"{"version":1,"claim":null,"error":"observation_changed","diagnostic":"allocate: claim_observation_changed"}"#;
        assert!(matches!(
            decode_receipt_with_modes(bytes, &mut None, false, &mut false, false, &mut None, true),
            Err(ClaimError::ObservationChanged)
        ));
        assert!(matches!(
            decode_receipt_with_modes(bytes, &mut None, false, &mut false, false, &mut None, false),
            Err(ClaimError::OutcomeUncertain)
        ));
        assert!(!filesystem_failure(
            &ClaimError::ObservationChanged,
            Some("allocate: claim_observation_changed")
        ));
        let invalid = br#"{"version":1,"claim":null,"error":"blocked","diagnostic":null,"directory_modes":[448,448,448]}"#;
        assert!(matches!(
            decode_receipt_with_modes(
                invalid, &mut None, false, &mut false, true, &mut None, false
            ),
            Err(ClaimError::OutcomeUncertain)
        ));
    }
    #[test]
    fn no_create_proof_is_only_an_explicit_negative_allocation_receipt() {
        let mut body = serde_json::json!({
            "version": 1, "claim": null, "error": "blocked", "diagnostic": null,
            "no_allocation_created": true
        });
        let decode = |body: &serde_json::Value, allocating| {
            decode_receipt_with_modes(
                &serde_json::to_vec(body).unwrap(),
                &mut None,
                false,
                &mut false,
                false,
                &mut None,
                allocating,
            )
        };
        assert!(matches!(decode(&body, true), Err(ClaimError::Blocked(_))));
        assert!(matches!(
            decode(&body, false),
            Err(ClaimError::OutcomeUncertain)
        ));
        body["error"] = serde_json::Value::Null;
        assert!(matches!(
            decode(&body, true),
            Err(ClaimError::OutcomeUncertain)
        ));
        body["error"] = serde_json::json!("blocked");
        body["allocation_receipt"] = serde_json::json!("R1;malformed");
        assert!(matches!(
            decode(&body, true),
            Err(ClaimError::OutcomeUncertain)
        ));
    }

    #[test]
    fn unusable_receipts_are_pending_but_explicit_unsafe_receipts_block() {
        for bytes in [
            br#"{"version":1,"claim":null,"error":null,"diagnostic":null}"#.as_slice(),
            br#"{"version":2,"claim":null,"error":"blocked","diagnostic":null}"#,
            b"not-json",
            br#"{"version":1,"claim":{},"error":null,"diagnostic":null}"#,
        ] {
            assert!(matches!(
                decode_receipt(bytes),
                Err(ClaimError::OutcomeUncertain)
            ));
        }
        assert!(matches!(
            decode_receipt(br#"{"version":1,"claim":null,"error":"blocked","diagnostic":null}"#),
            Err(ClaimError::Blocked(_))
        ));
        assert!(matches!(
            decode_receipt(
                br#"{"version":1,"claim":null,"error":"missing_source","diagnostic":null}"#
            ),
            Err(ClaimError::MissingSource)
        ));
    }
}
