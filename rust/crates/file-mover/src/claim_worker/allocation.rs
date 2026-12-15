//! Parent journal ordering and the guarded child allocation capsule.
use super::*;
use mover_store::StoreError;
use mover_store::allocations::{
    AllocationAuthorization, AllocationKind, AllocationObservation, AllocationPhase,
    AllocationReceipt, ClaimAllocation, ClaimAllocationRetirement, ClaimAttachOutcome,
    allocation_digest,
};

fn authorization(
    source: &mover_fs::SourceAuthorization,
    instance: &mover_fs::InstanceGuard,
) -> Result<AllocationAuthorization, ClaimError> {
    let enrollment = source
        .enrollment
        .as_ref()
        .ok_or(ClaimError::Blocked("allocation enrollment required"))?;
    let receipt: mover_fs::EnrollmentReceipt = serde_json::from_str(&enrollment.receipt)
        .map_err(|_| ClaimError::Blocked("allocation enrollment invalid"))?;
    receipt.validate(source)?;
    Ok(AllocationAuthorization {
        instance_id: receipt.state_instance_id,
        worker_epoch: instance.worker_epoch()?,
        binding: source.binding.encode(),
        scope_pin: source.observation.clone(),
    })
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Wire {
    id: i64,
    authorization: String,
    observation: String,
    receipt: Option<String>,
}
impl Wire {
    fn new(record: &ClaimAllocation) -> Result<Self, ClaimError> {
        Ok(Self {
            id: record.id,
            authorization: record.authorization.encode()?,
            observation: record.observation.encode()?,
            receipt: record
                .receipt
                .as_ref()
                .map(AllocationReceipt::encode)
                .transpose()?,
        })
    }
    pub(super) fn root_path(&self) -> Result<String, ClaimError> {
        Ok(AllocationObservation::decode(&self.observation)?.root_path)
    }
    pub(super) fn decode(
        &self,
        source: Option<&mover_fs::SourceAuthorization>,
        instance: &mover_fs::InstanceGuard,
        release: bool,
    ) -> Result<ClaimAllocation, ClaimError> {
        let auth = AllocationAuthorization::decode(&self.authorization)?;
        let obs = AllocationObservation::decode(&self.observation)?;
        let source = source.ok_or(ClaimError::Blocked(
            "allocation source authorization required",
        ))?;
        let receipt = self
            .receipt
            .as_ref()
            .map(|s| AllocationReceipt::decode(s))
            .transpose()?;
        if self.id <= 0
            || obs.kind != AllocationKind::Claim
            || obs.relative_path != format!(".file-mover/{}-{}", obs.job_id, obs.file_index)
            || auth != authorization(source, instance)?
            || receipt.is_some() != release
        {
            return Err(ClaimError::Blocked("allocation authority mismatch"));
        }
        if let Some(r) = &receipt
            && (r.allocation_id != self.id
                || r.descriptor_sha256 != allocation_digest(&auth, &obs)?
                || r.mode != 0o700
                || r.object.device != obs.root.device
                || r.object.uid != obs.root.uid)
        {
            return Err(ClaimError::Blocked("allocation receipt mismatch"));
        }
        Ok(ClaimAllocation {
            id: self.id,
            authorization: auth,
            observation: obs,
            receipt,
            phase: if release {
                AllocationPhase::Retiring
            } else {
                AllocationPhase::Prepared
            },
        })
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn allocate(
    store: &Store,
    guard: &LocalClaimLock,
    stop: &AtomicBool,
    job: &Accepted,
    observed: &ClaimIntent,
    directory_modes: [u32; 3],
    check_sizes: bool,
    retry: bool,
    diagnostic: &mut Option<String>,
) -> Result<Option<ClaimIntent>, ClaimError> {
    let source = guard.source_authorization().ok_or(ClaimError::Blocked(
        "allocation source authorization required",
    ))?;
    let auth = authorization(source, guard.instance()?)?;
    let obs = AllocationObservation {
        kind: AllocationKind::Claim,
        job_id: observed.job_id,
        file_index: observed.file_index as i64,
        attempt: 0,
        root_path: observed.root_path.clone(),
        relative_path: format!(".file-mover/{}", observed.private_name),
        root: observed.root.clone(),
        parent: observed.parent.clone(),
        namespace: observed.area.clone(),
        directory_modes,
        source_name: Some(observed.source_name.clone()),
        source: Some(observed.source.clone()),
        expected_size: job.recording.submission().files()[observed.file_index].expected_size(),
        size_policy_enabled: check_sizes,
    };
    // Refuse an oversized internal capsule before creating durable uncertainty.
    // The real ID cannot need more decimal bytes than i64::MAX.
    let bounded = serde_json::to_vec(&Request {
        assignment: Assignment::Allocate {
            version: 1,
            allocation: Wire {
                id: i64::MAX,
                authorization: auth.encode()?,
                observation: obs.encode()?,
                receipt: None,
            },
        },
        source_authorization: Some(source.clone()),
    })
    .map_err(|_| ClaimError::Blocked("allocation assignment encoding"))?;
    if bounded.len() > LIMIT {
        return Err(ClaimError::Blocked("claim assignment too large"));
    }
    mover_fs::qualification_pause("claim_allocation_before_prepare")?;
    let prepared = store.prepare_claim_allocation(auth, obs, retry, crate::now, checkpoint)?;
    let Some(prepared) = prepared else {
        return Ok(None);
    };
    mover_fs::qualification_pause("claim_allocation_prepared")?;
    let assignment = Assignment::Allocate {
        version: 1,
        allocation: Wire::new(&prepared)?,
    };
    let mut no_create = false;
    let result = (|| {
        let bytes = exchange_request(&assignment, guard, stop)?;
        let report: Receipt =
            serde_json::from_slice(&bytes).map_err(|_| ClaimError::OutcomeUncertain)?;
        let claim = decode_receipt_with_modes(
            &bytes, diagnostic, false, &mut false, false, &mut None, true,
        )
        .inspect_err(|error| {
            // The decoder validated the negative receipt's complete shape.
            no_create = report.no_allocation_created
                && matches!(
                    error,
                    ClaimError::MissingSource
                        | ClaimError::ExpectedSizeMismatch
                        | ClaimError::ObservationChanged
                        | ClaimError::Blocked(_)
                );
        })?;
        let receipt = AllocationReceipt::decode(
            report
                .allocation_receipt
                .as_deref()
                .ok_or(ClaimError::OutcomeUncertain)?,
        )?;
        Ok::<_, ClaimError>((claim, receipt))
    })();
    let (allocated, receipt) = match result {
        Ok(result) => result,
        Err(error) if no_create => {
            // Explicit pre-mkdir proof from an authenticated, actually exited
            // child retires metadata only. EEXIST/EIO/unknown outcomes never set it.
            store.finish_claim_allocation_retirement(
                &prepared,
                ClaimAllocationRetirement::NoCreate,
                checkpoint,
            )?;
            return Err(error);
        }
        Err(error) => return Err(error), // Prepared fences every unknown outcome.
    };
    let mut expected = observed.clone();
    expected.area = receipt.object.clone();
    if allocated != expected {
        return Err(ClaimError::OutcomeUncertain);
    }
    mover_fs::qualification_pause("claim_allocation_before_receipt")?;
    attach_fault(store, prepared.observation.job_id)?;
    let committed = store.receipt_and_attach_claim_allocation(
        &prepared,
        receipt,
        retry,
        attach_clock,
        checkpoint,
    )?;
    mover_fs::qualification_pause("claim_allocation_receipted")?;
    let refusal = match committed.outcome {
        ClaimAttachOutcome::Attached => {
            mover_fs::qualification_pause("claim_allocation_attached")?;
            return Ok(Some(allocated));
        }
        ClaimAttachOutcome::Refused => None,
        ClaimAttachOutcome::Cancelled => Some(StoreError::Cancelled),
        ClaimAttachOutcome::Capacity => Some(StoreError::AdmissionFull),
    };
    let receipted = committed.record;
    // Admission can expire during allocation. Persist Retiring BEFORE rmdir.
    let retiring = store.retire_claim_allocation(&receipted, checkpoint)?;
    mover_fs::qualification_pause("claim_allocation_retiring")?;
    request(
        &Assignment::Release {
            version: 1,
            allocation: Wire::new(&retiring)?,
        },
        guard,
        stop,
    )?;
    mover_fs::qualification_pause("claim_allocation_released")?;
    store.finish_claim_allocation_retirement(
        &retiring,
        ClaimAllocationRetirement::RemovedAndSynced,
        checkpoint,
    )?;
    mover_fs::qualification_pause("claim_allocation_retired")?;
    match refusal {
        Some(error) => Err(error.into()),
        None => Ok(None),
    }
}

fn attach_fault(store: &Store, job: i64) -> mover_store::Result<()> {
    #[cfg(not(feature = "nfs-qualification"))]
    let _ = (store, job);
    // Qualification-only post-create races use real writer transitions, not
    // fabricated replies. Production never reads this environment selector.
    #[cfg(feature = "nfs-qualification")]
    match std::env::var("FILE_MOVER_QUALIFICATION_CLAIM_ATTACH_REFUSAL")
        .ok()
        .as_deref()
    {
        Some("cancelled") => {
            store.admin_cancel(job, "qualification", crate::now())?;
        }
        Some("capacity") => store.configure_limits(u64::MAX, 1)?,
        _ => {}
    }
    Ok(())
}

fn attach_clock() -> i64 {
    #[cfg(feature = "nfs-qualification")]
    if std::env::var("FILE_MOVER_QUALIFICATION_CLAIM_ATTACH_EXPIRED")
        .ok()
        .as_deref()
        == Some("1")
    {
        return i64::MAX;
    }
    crate::now()
}

fn checkpoint(stage: &'static str) -> std::io::Result<()> {
    #[cfg(feature = "nfs-qualification")]
    mover_fs::qualification_pause(stage).map_err(std::io::Error::other)?;
    #[cfg(not(feature = "nfs-qualification"))]
    let _ = stage;
    Ok(())
}
