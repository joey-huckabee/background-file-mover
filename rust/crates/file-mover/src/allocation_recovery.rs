//! Startup allocation reconciliation and guarded, metadata-only inspection.
//! Filesystem work stays in supervised children; no SQL in those children.
use crate::{Config, payload};
use mover_fs::LocalClaimLock;
use mover_fs::allocation::recovery::Probe;
use mover_store::allocations::{
    AllocationAuthorization, AllocationChild, AllocationKind, AllocationObservation,
    AllocationPhase, AllocationReceipt, AllocationRecord, PendingAllocation, allocation_digest,
};
use mover_store::{Store, StoreError};
use serde::{Deserialize, Serialize};
use std::{
    io::{Read, Write},
    os::{fd::AsFd, unix::net::UnixStream},
    sync::atomic::AtomicBool,
    time::Duration,
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const LIMIT: usize = 393216; // Existing delivery assignment bound, not a deadline.

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RecordWire {
    id: i64,
    authorization: String,
    observation: String,
    phase: i64,
    receipt: Option<String>,
}
impl RecordWire {
    pub(crate) fn new(record: &AllocationRecord) -> Result<Self> {
        Ok(Self {
            id: record.id,
            authorization: record.authorization.encode()?,
            observation: record.observation.encode()?,
            phase: record.phase as i64,
            receipt: record
                .receipt
                .as_ref()
                .map(AllocationReceipt::encode)
                .transpose()?,
        })
    }
    pub(crate) fn decode(self) -> Result<AllocationRecord> {
        if self.id <= 0 {
            return Err("invalid allocation id".into());
        }
        Ok(AllocationRecord {
            id: self.id,
            authorization: AllocationAuthorization::decode(&self.authorization)?,
            observation: AllocationObservation::decode(&self.observation)?,
            phase: match self.phase {
                0 => AllocationPhase::Prepared,
                1 => AllocationPhase::Receipted,
                2 => AllocationPhase::Attached,
                3 => AllocationPhase::Retiring,
                _ => return Err("invalid allocation phase".into()),
            },
            receipt: self
                .receipt
                .as_deref()
                .map(AllocationReceipt::decode)
                .transpose()?,
        })
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ChildWire {
    name: String,
    object: String,
    mode: Option<u32>,
}
#[derive(Clone, Copy, Serialize, Deserialize)]
enum Action {
    Inspect,
    CreateAbsent,
    ConfirmRetiredAbsent,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    version: u32,
    action: Action,
    record: RecordWire,
    source_root: String,
    source_authorization: mover_fs::SourceAuthorization,
    destination_authorization: Option<mover_fs::DestinationAuthorization>,
    children: Vec<ChildWire>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    version: u32,
    allocation_id: i64,
    descriptor_sha256: String,
    probe: Option<Probe>,
    receipt: Option<String>,
    absence_synced: bool,
    error: Option<String>,
}
/// Internal one-shot guarded reconciliation. No deletion or adoption.
pub fn worker() -> Result<()> {
    let mut channel = UnixStream::from(std::io::stderr().as_fd().try_clone_to_owned()?);
    channel.set_read_timeout(Some(Duration::from_secs(3)))?;
    channel.set_write_timeout(Some(Duration::from_secs(3)))?;
    let instance = mover_fs::InstanceGuard::receive(&mut channel)?;
    let mut bytes = Vec::new();
    (&mut channel)
        .take(LIMIT as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > LIMIT {
        return Err("allocation inspection frame too large".into());
    }
    let request: Request = serde_json::from_slice(&bytes)?;
    if request.version != 1 {
        return Err("invalid allocation inspection version".into());
    }
    let record = request.record.decode()?;
    let children = request
        .children
        .into_iter()
        .map(|child| {
            if child.name.is_empty()
                || child.name.contains('/')
                || child.name.len() > 4095
                || [".", ".."].contains(&child.name.as_str())
                || child.name.chars().any(char::is_control)
            {
                return Err("invalid allocation child scope".into());
            }
            Ok(AllocationChild {
                name: child.name,
                object: mover_core::ObjectIdentity::decode(&child.object)
                    .ok_or("invalid allocation child identity")?,
                mode: child.mode,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    instance.validate()?;
    let mut reply = Reply {
        version: 1,
        allocation_id: record.id,
        descriptor_sha256: allocation_digest(&record.authorization, &record.observation)?,
        probe: None,
        receipt: None,
        absence_synced: false,
        error: None,
    };
    let result = (|| -> Result<()> {
        match request.action {
            Action::Inspect => {
                reply.probe = Some(mover_fs::allocation::recovery::inspect(
                    &record,
                    &request.source_root,
                    &request.source_authorization,
                    request.destination_authorization.as_ref(),
                    &children,
                )?)
            }
            Action::CreateAbsent => {
                reply.receipt = Some(
                    mover_fs::allocation::recovery::create_absent(
                        &record,
                        &request.source_root,
                        &request.source_authorization,
                    )?
                    .encode()?,
                )
            }
            Action::ConfirmRetiredAbsent => {
                mover_fs::allocation::recovery::confirm_retired_absent(
                    &record,
                    &request.source_root,
                    &request.source_authorization,
                )?;
                reply.absence_synced = true;
            }
        }
        instance.validate()?;
        Ok(())
    })();
    if result.is_err() {
        reply.probe = None;
        reply.receipt = None;
        reply.absence_synced = false;
        reply.error = Some("allocation_scope_unavailable".into());
    }
    channel.write_all(&serde_json::to_vec(&reply)?)?;
    Ok(())
}
fn exchange(
    store: &Store,
    record: &AllocationRecord,
    source: &LocalClaimLock,
    destination: &LocalClaimLock,
    stop: &AtomicBool,
    action: Action,
) -> Result<Reply> {
    let children = if record.observation.kind == AllocationKind::Directory {
        store.allocation_children(record.id)?
    } else {
        Vec::new()
    };
    let request = Request {
        version: 1,
        action,
        record: RecordWire::new(record)?,
        source_root: source.source_path().into(),
        source_authorization: source
            .source_authorization()
            .cloned()
            .ok_or("source authorization required")?,
        // Shared custody intentionally carries no per-job authorization. Use the
        // current durable job binding/pin; the child checks these against both
        // the live destination and the journal descriptor before any effect.
        destination_authorization: if record.observation.kind == AllocationKind::Claim {
            None
        } else {
            let job = store
                .get(record.observation.job_id)?
                .ok_or(StoreError::CorruptState)?;
            Some(mover_fs::DestinationAuthorization {
                binding: serde_json::from_str(
                    job.context
                        .destination_binding
                        .as_deref()
                        .ok_or(StoreError::DestinationEnrollmentRequired)?,
                )?,
                observation: store
                    .destination_observation(record.observation.job_id)?
                    .ok_or(StoreError::DestinationEnrollmentRequired)?,
            })
        },
        children: children
            .into_iter()
            .map(|child| ChildWire {
                name: child.name,
                object: child.object.encode(),
                mode: child.mode,
            })
            .collect(),
    };
    let bytes = serde_json::to_vec(&request)?;
    if bytes.len() > LIMIT {
        return Err("allocation inspection frame too large".into());
    }
    let reply = payload::exchange(
        &bytes,
        "--internal-allocation-worker",
        source,
        destination,
        stop,
        32768,
    )?;
    let reply: Reply = serde_json::from_slice(&reply)?;
    if reply.version != 1
        || reply.allocation_id != record.id
        || reply.error.is_some()
        || reply.descriptor_sha256 != allocation_digest(&record.authorization, &record.observation)?
    {
        return Err("allocation inspection refused or uncertain".into());
    }
    Ok(reply)
}
fn probe(
    store: &Store,
    record: &AllocationRecord,
    source: &LocalClaimLock,
    destination: &LocalClaimLock,
    stop: &AtomicBool,
) -> Result<Probe> {
    let reply = exchange(store, record, source, destination, stop, Action::Inspect)?;
    if reply.receipt.is_some() || reply.absence_synced {
        return Err("unexpected effect proof in inspection reply".into());
    }
    reply
        .probe
        .ok_or_else(|| "allocation inspection missing result".into())
}

/// Existing-state, offline metadata page. This never opens a payload filesystem.
/// Requires the same exclusive worker/instance guards as --check-state.
pub fn inspect_pending(config: Config, after: i64, limit: u32) -> Result<()> {
    if after < 0 || limit == 0 || limit > mover_store::allocations::PENDING_PAGE_LIMIT {
        return Err(StoreError::InvalidContext.into());
    }
    let instance = mover_fs::InstanceGuard::for_database(&config.state_database)?;
    instance.validate_database(&config.state_database)?;
    instance.prepare_workers()?;
    let state = mover_store::StateInspection::open(&config.state_database)?;
    mover_fs::validate_inspected_state(&state)?;
    let rows = state.pending_allocations(after, limit)?;
    instance.validate_reader_database(&config.state_database)?;
    let next_after = if rows.len() == limit as usize {
        rows.last().map(PendingAllocation::last_id)
    } else {
        None
    };
    let member_count = rows
        .iter()
        .map(PendingAllocation::member_count)
        .sum::<usize>();
    let rows = rows.into_iter().map(inspection_unit).collect::<Vec<_>>();
    println!(
        "{}",
        serde_json::json!({"schema_version":state.summary().schema_version,
        "allocations":rows,"after":after,"next_after":next_after,"page_limit":limit,
        "member_count":member_count,"group_count":rows.len(),
        "read_only":true,"payload_filesystem_inspected":false,"reconciliation_applied":false})
    );
    Ok(())
}

fn inspection_unit(unit: PendingAllocation) -> serde_json::Value {
    match unit {
        PendingAllocation::Object(row) => serde_json::json!({
            "allocation_id":row.id,"last_allocation_id":row.id,"member_count":1,
            "job_id":row.observation.job_id.to_string(),
            "kind":format!("{:?}",row.observation.kind),"phase":format!("{:?}",row.phase),
            "file_index":row.observation.file_index,"attempt":row.observation.attempt,
            "root_path":row.observation.root_path,"relative_path":row.observation.relative_path,
            "positive_receipt":row.receipt.is_some(),"fenced":true
        }),
        PendingAllocation::Chain(chain) => {
            let first = &chain.plans[0];
            let members = chain
                .plans
                .iter()
                .map(|plan| {
                    let parent = match &plan.parent {
                        mover_store::allocations::chain::ChainParent::Known(object, mode) => {
                            serde_json::json!({"observed_identity":object.encode(),"mode":mode})
                        }
                        mover_store::allocations::chain::ChainParent::Prior(slot) => {
                            serde_json::json!({"prior_slot":slot,
                            "prior_allocation_id":chain.plans[*slot].id()})
                        }
                    };
                    serde_json::json!({"allocation_id":plan.id(),"slot":plan.slot,
                    "kind":format!("{:?}",plan.kind),"file_index":plan.file_index(),
                    "attempt":plan.attempt,"relative_path":plan.relative_path,
                    "parent":parent,"positive_receipt":false})
                })
                .collect::<Vec<_>>();
            serde_json::json!({"allocation_id":first.id(),
                "last_allocation_id":chain.plans.last().unwrap().id(),
                "job_id":first.job.to_string(),"kind":"Chain","phase":"Prepared",
                "codec":"P1","member_count":members.len(),"members":members,
                "root_path":first.root_path,"positive_receipt":false,"fenced":true})
        }
    }
}
fn pending_units(store: &Store, job: i64) -> Result<Vec<PendingAllocation>> {
    let mut after = 0;
    let mut out = Vec::new();
    loop {
        let page = store.pending_allocations_for_job(job, after, 64)?;
        let complete = page.len() < 64;
        if let Some(last) = page.last() {
            after = last.last_id();
        }
        out.extend(page);
        if complete {
            return Ok(out);
        }
    }
}

fn pending_job(store: &Store, job: i64) -> Result<Vec<AllocationRecord>> {
    let mut after = 0;
    let mut out = Vec::new();
    loop {
        let page = store.pending_allocation_objects_for_job(job, after, 64)?;
        let complete = page.len() < 64;
        if let Some(last) = page.last() {
            after = last.id
        }
        out.extend(page);
        if complete {
            return Ok(out);
        }
    }
}
fn recovered_claim_attach(
    store: &Store,
    records: &[AllocationRecord],
) -> mover_store::Result<bool> {
    // Test-only routing control after real receipt inspection, before attach.
    // The store's actual refusal/rollback controls live in mover-store tests.
    #[cfg(feature = "nfs-qualification")]
    match std::env::var("FILE_MOVER_QUALIFICATION_RECOVERED_CLAIM_REFUSAL")
        .ok()
        .as_deref()
    {
        Some("object") => return Err(StoreError::SourceObjectFenced),
        Some("permit") => return Err(StoreError::SourcePermitMissing),
        _ => (),
    }
    store.attach_recovered_claims(records, crate::now, mover_fs::allocation::checkpoint)
}
fn fence(store: &Store, records: &[AllocationRecord], reason: &'static str) -> Result<()> {
    for record in records {
        store.mark_allocation_fence(record, reason, crate::now())?;
        eprintln!(
            "Allocation fenced: id={} job={} kind={:?} phase={:?} reason={reason}",
            record.id, record.observation.job_id, record.observation.kind, record.phase
        );
    }
    Ok(())
}
fn continuable(phase: AllocationPhase, observation: &Probe) -> bool {
    use mover_fs::allocation::recovery::ObjectState;
    match (phase, observation.state) {
        (AllocationPhase::Prepared | AllocationPhase::Retiring, ObjectState::Absent) => {
            observation.local_visibility
        }
        (AllocationPhase::Receipted, ObjectState::ReceiptMatches) => true,
        _ => false,
    }
}
fn inspect_job(
    store: &Store,
    records: &[AllocationRecord],
    source: &LocalClaimLock,
    destination: &LocalClaimLock,
    stop: &AtomicBool,
) -> Result<Option<&'static str>> {
    use mover_fs::allocation::recovery::ObjectState;
    for record in records {
        let observation = match probe(store, record, source, destination, stop) {
            Ok(probe) => probe,
            Err(error) => {
                if stop.load(std::sync::atomic::Ordering::Relaxed)
                    || error.downcast_ref::<StoreError>().is_some()
                {
                    return Err(error);
                }
                return Ok(Some("scope observation unavailable"));
            }
        };
        let accepted = continuable(record.phase, &observation);
        if !accepted {
            return Ok(Some(match observation.state {
                ObjectState::Absent => "absence is missing or remote-untrusted",
                ObjectState::UnreceiptedPresent => "present object has no ownership receipt",
                ObjectState::ReceiptChanged => "receipted object identity or mode changed",
                ObjectState::ExtraContent => "receipted directory contains unproven content",
                ObjectState::RenamedReceipt => "receipted inode was renamed; preserve it",
                ObjectState::ReceiptMatches => {
                    "Retiring object remains; deletion is not authorized"
                }
            }));
        }
    }
    Ok(None)
}
fn reconcile_job(
    config: &Config,
    store: &Store,
    job: i64,
    source: &LocalClaimLock,
    stop: &AtomicBool,
) -> Result<()> {
    let units = pending_units(store, job)?;
    if units
        .iter()
        .any(|unit| matches!(unit, PendingAllocation::Chain(_)))
    {
        // P1 parent identities have not been positively receipted. Names of
        // planned children are not ownership; neither empty nor populated
        // groups are decomposed into invented O1 descriptors or replayed.
        // In particular, our own partially created child names do not cause a
        // startup corruption/global refusal: preserve and fence the whole job.
        for unit in &units {
            store.mark_pending_allocation_fence(
                unit,
                "Prepared chain has no durable ownership receipts",
                crate::now(),
            )?;
            eprintln!(
                "Allocation group fenced: first={} last={} job={} members={}",
                unit.first_id(),
                unit.last_id(),
                job,
                unit.member_count()
            );
        }
        return Ok(());
    }
    let records = pending_job(store, job)?;
    if records.is_empty() {
        return Ok(());
    }
    let claim = records
        .iter()
        .all(|r| r.observation.kind == AllocationKind::Claim);
    if !claim
        && records
            .iter()
            .any(|r| r.observation.kind == AllocationKind::Claim)
    {
        return fence(store, &records, "mixed source/destination uncertainty");
    }
    let state = store.get(job)?.ok_or(StoreError::CorruptState)?;
    let destination = if claim {
        None
    } else {
        let binding = state
            .context
            .destination_binding
            .as_deref()
            .ok_or(StoreError::DestinationEnrollmentRequired)?;
        let binding = serde_json::from_str(binding)?;
        let pin = store.destination_observation(job)?;
        match crate::bootstrap::acquire_destination(
            &state.context.destination_path,
            &binding,
            pin.as_deref(),
            stop,
            source.instance()?,
        ) {
            Ok(guard) => Some(guard),
            Err(error) => {
                if stop.load(std::sync::atomic::Ordering::Relaxed) {
                    return Err(error.into());
                }
                return fence(store, &records, "destination scope unavailable");
            }
        }
    };
    let target = destination.as_ref().unwrap_or(source);
    if let Some(reason) = inspect_job(store, &records, source, target, stop)? {
        return fence(store, &records, reason);
    }
    if stop.load(std::sync::atomic::Ordering::Relaxed) {
        return Err("allocation reconciliation stopped".into());
    }
    // Cancellation/deadline/byte/size policy may refuse continuation, but never
    // discard uncertainty. Retiring absence is metadata-only and handled first.
    for record in records
        .iter()
        .filter(|r| r.phase == AllocationPhase::Retiring)
    {
        let reply = match exchange(
            store,
            record,
            source,
            target,
            stop,
            Action::ConfirmRetiredAbsent,
        ) {
            Ok(reply) => reply,
            Err(error) if error.downcast_ref::<StoreError>().is_some() => return Err(error),
            Err(_) if !stop.load(std::sync::atomic::Ordering::Relaxed) => {
                return fence(
                    store,
                    &pending_job(store, job)?,
                    "retirement absence remained uncertain",
                );
            }
            Err(error) => return Err(error),
        };
        if reply.probe.is_some() || reply.receipt.is_some() || !reply.absence_synced {
            return Err("invalid retirement absence proof".into());
        }
        store.finish_claim_allocation_retirement(
            record,
            mover_store::allocations::ClaimAllocationRetirement::RemovedAndSynced,
            mover_fs::allocation::checkpoint,
        )?;
    }
    let mut records = pending_job(store, job)?;
    if records.is_empty() {
        store.finish_allocation_reconciliation(job)?;
        return Ok(());
    }
    if claim {
        if !crate::size_policy_ok(store, &state, config.check_expected_sizes)?
            || !store.claim_admissible(job, crate::now)?
        {
            return fence(store, &records, "current claim admission refused");
        }
        let checking =
            state.recording.submission().producer().is_none() || config.check_expected_sizes;
        if checking
            && records.iter().any(|r| {
                state.recording.submission().files()[r.observation.file_index as usize]
                    .expected_size()
                    .is_some_and(|n| r.observation.source.as_ref().is_none_or(|s| s.size != n))
            })
        {
            return fence(store, &records, "current expected-size policy refused");
        }
        match store.claim_capacity(0) {
            Ok(()) => (),
            Err(StoreError::AdmissionFull) => {
                return fence(store, &records, "current retained-byte capacity refused");
            }
            Err(error) => return Err(error.into()),
        }
        for record in &mut records {
            if record.phase == AllocationPhase::Prepared {
                let reply =
                    match exchange(store, record, source, target, stop, Action::CreateAbsent) {
                        Ok(reply) => reply,
                        Err(error) if error.downcast_ref::<StoreError>().is_some() => {
                            return Err(error);
                        }
                        Err(_) if !stop.load(std::sync::atomic::Ordering::Relaxed) => {
                            return fence(
                                store,
                                &pending_job(store, job)?,
                                "exclusive create remained uncertain",
                            );
                        }
                        Err(error) => return Err(error),
                    };
                if reply.probe.is_some() || reply.absence_synced {
                    return Err("invalid recovered-create proof".into());
                }
                let receipt = AllocationReceipt::decode(
                    reply
                        .receipt
                        .as_deref()
                        .ok_or("missing recovered-create receipt")?,
                )?;
                *record = store.receipt_claim_allocation(
                    record,
                    receipt,
                    mover_fs::allocation::checkpoint,
                )?;
            }
        }
        let outcome = recovered_claim_attach(store, &records);
        match outcome {
            Ok(true) => (),
            Ok(false) => {
                return fence(store, &records, "current claim attach admission refused");
            }
            Err(StoreError::SourceObjectFenced) => {
                return fence(store, &records, "current claim attach source object fenced");
            }
            Err(StoreError::SourcePermitMissing) => {
                return fence(
                    store,
                    &records,
                    "current claim attach source permit missing",
                );
            }
            Err(error) => return Err(error.into()),
        }
    } else if let Err(error) =
        crate::delivery_worker::recover_allocations(store, &state, &records, source, target, stop)
    {
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(error);
        }
        // SQL errors after effects retain safe startup failure (JOB-014).
        // A known admission refusal or guarded child refusal fences only
        // the still-pending allocation records. Do not print raw errors.
        if let Some(store_error) = error.downcast_ref::<StoreError>()
            && !matches!(
                store_error,
                StoreError::AdmissionFull
                    | StoreError::Cancelled
                    | StoreError::AllocationRecoveryRequired
                    | StoreError::InvalidContext
            )
        {
            return Err(error);
        }
        let remaining = pending_job(store, job)?;
        if remaining.is_empty() {
            store.finish_allocation_reconciliation(job)?;
            return Ok(());
        }
        return fence(
            store,
            &remaining,
            "guarded destination continuation refused",
        );
    }
    let remaining = pending_job(store, job)?;
    if remaining.is_empty() {
        store.finish_allocation_reconciliation(job)?;
        Ok(())
    } else {
        fence(store, &remaining, "normal attachment remains unavailable")
    }
}
/// Runs after full typed validation/enrollment/current limits, before readers,
/// transfer workers and READY. Pages release the writer; no new shutdown budget.
pub(crate) fn startup(
    config: &Config,
    store: &Store,
    source: &LocalClaimLock,
    stop: &AtomicBool,
) -> Result<()> {
    if !crate::pre_effect(stop, "allocation presence", || {
        store.has_pending_allocations()
    })? {
        return Ok(());
    }
    let mut after = 0;
    let mut through = None;
    let mut seen = std::collections::BTreeSet::new();
    loop {
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            return Err("allocation reconciliation stopped".into());
        }
        let page = crate::pre_effect(stop, "allocation discovery", || {
            store.pending_allocation_jobs(after, through)
        })?;
        for job in page.quarantined_jobs {
            if seen.insert(job) {
                crate::logging::diagnostic_line!(
                    Info,
                    "quarantined_allocation_continuation_skipped",
                    Some(job),
                    None,
                    eprintln!(
                        "Job {job} quarantined_allocation_continuation_skipped; \
                         pending facts preserved without observation or continuation"
                    )
                );
            }
        }
        for job in page.jobs {
            // Fenced rows stay pending and can span multiple physical pages.
            // Inspect/fence each affected job once in this finite startup pass.
            if seen.insert(job) {
                reconcile_job(config, store, job, source, stop)?;
            }
        }
        if page.complete {
            store.complete_allocation_startup()?;
            return Ok(());
        }
        after = page.last;
        through = Some(page.through);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mover_fs::allocation::recovery::ObjectState;
    #[test]
    fn recovery_table_never_authorizes_unreceipted_or_uncertain_objects() {
        for phase in [
            AllocationPhase::Prepared,
            AllocationPhase::Receipted,
            AllocationPhase::Retiring,
            AllocationPhase::Attached,
        ] {
            for state in [
                ObjectState::Absent,
                ObjectState::UnreceiptedPresent,
                ObjectState::ReceiptMatches,
                ObjectState::ReceiptChanged,
                ObjectState::ExtraContent,
                ObjectState::RenamedReceipt,
            ] {
                for local in [false, true] {
                    let probe = Probe {
                        state,
                        object: None,
                        mode: None,
                        local_visibility: local,
                    };
                    let expected = phase == AllocationPhase::Receipted
                        && state == ObjectState::ReceiptMatches
                        || local
                            && state == ObjectState::Absent
                            && matches!(
                                phase,
                                AllocationPhase::Prepared | AllocationPhase::Retiring
                            );
                    assert_eq!(
                        continuable(phase, &probe),
                        expected,
                        "{phase:?}/{state:?}/{local}"
                    );
                }
            }
        }
    }
}
