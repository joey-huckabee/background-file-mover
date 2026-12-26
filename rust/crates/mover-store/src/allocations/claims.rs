//! Writer-owned claim allocation transitions. No filesystem operations here.
use super::*;

/// Qualification checkpoint; production passes a function that cannot fail or block.
pub type AllocationCheckpoint = fn(&'static str) -> std::io::Result<()>;

/// Proof from an authenticated child that has actually exited, never a timeout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClaimAllocationRetirement {
    NoCreate,
    // Live identity-checked rmdir+sync, or the cold recovery table's guarded
    // local absence+sync after actual old-worker exclusion. Never NFS NOENT.
    RemovedAndSynced,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClaimAllocation {
    pub id: i64,
    pub authorization: AllocationAuthorization,
    pub observation: AllocationObservation,
    pub phase: AllocationPhase,
    pub receipt: Option<AllocationReceipt>,
}
impl ClaimAllocation {
    pub fn intent(&self) -> Result<ClaimIntent> {
        let o = &self.observation;
        Ok(ClaimIntent {
            job_id: o.job_id,
            file_index: usize::try_from(o.file_index).map_err(|_| StoreError::CorruptState)?,
            root_path: o.root_path.clone(),
            source_name: o.source_name.clone().ok_or(StoreError::CorruptState)?,
            private_name: format!("{}-{}", o.job_id, o.file_index),
            root: o.root.clone(),
            parent: o.parent.clone(),
            area: self
                .receipt
                .as_ref()
                .map_or_else(|| o.namespace.clone(), |r| r.object.clone()),
            source: o.source.clone().ok_or(StoreError::CorruptState)?,
        })
    }
}
fn read(c: &Connection, job: i64, index: usize) -> Result<Option<ClaimAllocation>> {
    let mut q = c.prepare(concat!(
        "SELECT allocation_id,authorization,observation,phase,receipt ",
        "FROM allocation_intents WHERE job_id=?1 AND kind=0 AND file_index=?2"
    ))?;
    let mut rows = q.query(params![job, index as i64])?;
    let Some(r) = rows.next()? else {
        return Ok(None);
    };
    let result = ClaimAllocation {
        id: r.get(0)?,
        authorization: AllocationAuthorization::decode(&r.get::<_, String>(1)?)?,
        observation: AllocationObservation::decode(&r.get::<_, String>(2)?)?,
        phase: match r.get::<_, i64>(3)? {
            0 => AllocationPhase::Prepared,
            1 => AllocationPhase::Receipted,
            2 => AllocationPhase::Attached,
            3 => AllocationPhase::Retiring,
            _ => return corrupt(),
        },
        receipt: r
            .get::<_, Option<String>>(4)?
            .map(|s| AllocationReceipt::decode(&s))
            .transpose()?,
    };
    if rows.next()?.is_some()
        || result.id <= 0
        || result.observation.kind != AllocationKind::Claim
        || result.observation.job_id != job
        || result.observation.file_index != index as i64
    {
        return corrupt();
    }
    Ok(Some(result))
}
fn exact(c: &Connection, expected: &ClaimAllocation) -> Result<ClaimAllocation> {
    let found = read(
        c,
        expected.observation.job_id,
        expected.observation.file_index as usize,
    )?
    .ok_or(StoreError::CorruptState)?;
    if found != *expected {
        return corrupt();
    }
    custody::require_normal_effects(c, found.observation.job_id)?;
    Ok(found)
}
fn authority(
    c: &Connection,
    auth: &AllocationAuthorization,
    obs: &AllocationObservation,
) -> Result<()> {
    auth.encode()?;
    obs.encode()?;
    struct Scope {
        root: String,
        name: String,
        expected: Option<String>,
        source: Option<String>,
        binding: Option<String>,
        pin: Option<String>,
        instance: String,
    }
    // Job membership/context are immutable while retained. Indexed scope reads
    // avoid reconstructing every file twice more per allocation (#140/#142).
    let scope = c
        .query_row(
            concat!(
                "SELECT j.source_root_path,CASE WHEN j.source_relative_directory='' ",
                "THEN f.relative_path ELSE j.source_relative_directory||'/'||f.relative_path END,",
                "f.expected_size,e.source_path,e.binding,e.observation,m.value ",
                "FROM jobs j JOIN files f ON f.job_id=j.job_id ",
                "LEFT JOIN source_enrollment e ON e.singleton=1 ",
                "JOIN metadata m ON m.key='instance_id' WHERE j.job_id=?1 AND f.file_index=?2"
            ),
            params![obs.job_id, obs.file_index],
            |r| {
                Ok(Scope {
                    root: r.get(0)?,
                    name: r.get(1)?,
                    expected: r.get(2)?,
                    source: r.get(3)?,
                    binding: r.get(4)?,
                    pin: r.get(5)?,
                    instance: r.get(6)?,
                })
            },
        )
        .optional()?
        .ok_or(StoreError::InvalidContext)?;
    if obs.kind != AllocationKind::Claim
        || auth.instance_id != scope.instance
        || obs.root_path != scope.root
        || obs.relative_path != format!(".file-mover/{}-{}", obs.job_id, obs.file_index)
        || obs.source_name.as_ref() != Some(&scope.name)
        || obs.expected_size.map(|n| n.to_string()) != scope.expected
        || scope.source.as_ref() != Some(&obs.root_path)
        || scope.binding.as_ref() != Some(&auth.binding)
        || scope.pin.as_ref() != Some(&auth.scope_pin)
    {
        return Err(StoreError::InvalidContext);
    }
    Ok(())
}
pub(crate) fn unresolved(c: &Connection, id: i64) -> Result<bool> {
    Ok(c.query_row(
        "SELECT EXISTS(SELECT 1 FROM allocation_intents WHERE job_id=?1 AND phase!=2)",
        [id],
        |r| r.get(0),
    )?)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClaimAttachOutcome {
    Attached,
    Refused,
    Cancelled,
    Capacity,
}
#[derive(Debug)]
pub struct ClaimAllocationCommit {
    pub record: ClaimAllocation,
    pub outcome: ClaimAttachOutcome,
}
fn receipt_in(
    c: &Connection,
    expected: &ClaimAllocation,
    receipt: AllocationReceipt,
) -> Result<ClaimAllocation> {
    let mut found = exact(c, expected)?;
    let o = &found.observation;
    receipt.encode()?;
    if found.phase != AllocationPhase::Prepared
        || receipt.allocation_id != found.id
        || receipt.descriptor_sha256 != allocation_digest(&found.authorization, o)?
        || receipt.mode != 0o700
        || receipt.object.device != o.root.device
        || receipt.object.uid != o.root.uid
        || [&o.root, &o.parent, &o.namespace]
            .iter()
            .any(|v| v.inode == receipt.object.inode)
    {
        return corrupt();
    }
    c.execute(
        "UPDATE allocation_intents SET phase=1,receipt=?2 WHERE allocation_id=?1",
        params![found.id, receipt.encode()?],
    )?;
    found.phase = AllocationPhase::Receipted;
    found.receipt = Some(receipt);
    Ok(found)
}
impl Store {
    pub fn claim_allocation(&self, job: i64, index: usize) -> Result<Option<ClaimAllocation>> {
        self.call(move |db| read(&db.connection, job, index))
    }
    /// Commit before dispatch. A retry clock is sampled inside the writer transaction.
    pub fn prepare_claim_allocation(
        &self,
        auth: AllocationAuthorization,
        obs: AllocationObservation,
        retry: bool,
        clock: impl FnOnce() -> i64 + Send + 'static,
        checkpoint: AllocationCheckpoint,
    ) -> Result<Option<ClaimAllocation>> {
        self.call(move |db| {
            let tx = db
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            custody::require_normal_effects(&tx, obs.job_id)?;
            authority(&tx, &auth, &obs)?;
            custody::require_claim_object(
                &tx,
                &obs.root,
                obs.source.as_ref().ok_or(StoreError::InvalidContext)?,
                &obs.relative_path,
            )?;
            if read(&tx, obs.job_id, obs.file_index as usize)?.is_some() {
                // Existing metadata never grants permission to redispatch mkdir,
                // even when the descriptor matches or the row is Attached.
                return Err(StoreError::AllocationRecoveryRequired);
            }
            if unresolved(&tx, obs.job_id)? {
                return Err(StoreError::AllocationRecoveryRequired);
            }
            if load_claim(&tx, obs.job_id, obs.file_index as usize)?.is_some() {
                return Err(StoreError::InvalidContext);
            }
            if retry {
                let now = clock();
                if now < 0 {
                    return Err(StoreError::InvalidContext);
                }
                if !missing_retry::admissible(&tx, obs.job_id, now)? {
                    tx.commit()?;
                    return Ok(None);
                }
            }
            if cancellations::requested(&tx, obs.job_id)? {
                return Err(StoreError::Cancelled);
            }
            if let Some((_, bytes)) = db.limits {
                check_retained_bytes(&tx, obs.source.as_ref().unwrap().size, bytes, false, 0)?;
            }
            let id: i64 = tx.query_row(
                "SELECT next_id FROM allocation_sequence WHERE singleton=1",
                [],
                |r| r.get(0),
            )?;
            let next = id
                .checked_add(1)
                .filter(|_| id > 0)
                .ok_or(StoreError::CorruptState)?;
            tx.execute(
                "UPDATE allocation_sequence SET next_id=?1 WHERE singleton=1",
                [next],
            )?;
            tx.execute(
                "INSERT INTO allocation_intents VALUES(?1,?2,0,?3,0,?4,?5,?6,?7,0,NULL)",
                params![
                    id,
                    obs.job_id,
                    obs.file_index,
                    obs.root_path,
                    obs.relative_path,
                    auth.encode()?,
                    obs.encode()?
                ],
            )?;
            checkpoint("claim_allocation_prepare_before_commit")?;
            tx.commit()?;
            checkpoint("claim_allocation_prepare_after_commit")?;
            Ok(Some(ClaimAllocation {
                id,
                authorization: auth,
                observation: obs,
                phase: AllocationPhase::Prepared,
                receipt: None,
            }))
        })
    }
    /// Only an authenticated, fully exited allocation child supplies this positive receipt.
    pub fn receipt_claim_allocation(
        &self,
        expected: &ClaimAllocation,
        receipt: AllocationReceipt,
        checkpoint: AllocationCheckpoint,
    ) -> Result<ClaimAllocation> {
        let expected = expected.clone();
        self.call(move |db| {
            let tx = db
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let found = receipt_in(&tx, &expected, receipt)?;
            checkpoint("claim_allocation_receipt_before_commit")?;
            tx.commit()?;
            checkpoint("claim_allocation_receipt_after_commit")?;
            Ok(found)
        })
    }
    /// One owner command/COMMIT on success: receipt and normal intent become
    /// durable together, before Apply can use the area. Refusal commits only
    /// Receipted, so the original identity-checked Retiring path still applies.
    pub fn receipt_and_attach_claim_allocation(
        &self,
        expected: &ClaimAllocation,
        receipt: AllocationReceipt,
        retry: bool,
        clock: impl FnOnce() -> i64 + Send + 'static,
        checkpoint: AllocationCheckpoint,
    ) -> Result<ClaimAllocationCommit> {
        let expected = expected.clone();
        self.call(move |db| {
            let mut tx = db
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let mut record = receipt_in(&tx, &expected, receipt)?;
            authority(&tx, &record.authorization, &record.observation)?;
            checkpoint("claim_allocation_receipt_before_commit")?;
            let mut outcome = if retry {
                let now = clock();
                if now < 0 {
                    return Err(StoreError::InvalidContext);
                }
                if missing_retry::admissible(&tx, record.observation.job_id, now)? {
                    ClaimAttachOutcome::Attached
                } else {
                    ClaimAttachOutcome::Refused
                }
            } else if cancellations::requested(&tx, record.observation.job_id)? {
                ClaimAttachOutcome::Cancelled
            } else {
                ClaimAttachOutcome::Attached
            };
            if outcome == ClaimAttachOutcome::Attached {
                let mut attach = tx.savepoint()?;
                attach.execute(
                    "UPDATE allocation_intents SET phase=2 WHERE allocation_id=?1",
                    [record.id],
                )?;
                match begin_claim_in(&attach, &record.intent()?, None, db.limits) {
                    Ok(true) => {
                        attach.commit()?;
                        record.phase = AllocationPhase::Attached;
                    }
                    Err(error @ (StoreError::AdmissionFull | StoreError::Cancelled)) => {
                        // Roll back only the attempted normal intent. The
                        // positive allocation receipt must survive refusal.
                        attach.rollback()?;
                        attach.commit()?;
                        outcome = if matches!(error, StoreError::Cancelled) {
                            ClaimAttachOutcome::Cancelled
                        } else {
                            ClaimAttachOutcome::Capacity
                        };
                    }
                    Ok(false) => return corrupt(),
                    Err(error) => return Err(error),
                }
            }
            if outcome == ClaimAttachOutcome::Attached {
                checkpoint("claim_allocation_attach_before_commit")?;
            }
            tx.commit()?;
            checkpoint("claim_allocation_receipt_after_commit")?;
            if outcome == ClaimAttachOutcome::Attached {
                checkpoint("claim_allocation_attach_after_commit")?;
            }
            Ok(ClaimAllocationCommit { record, outcome })
        })
    }
    /// Atomic normal custody + Attached. Admission refusal leaves Receipted intact.
    pub fn attach_claim_allocation(
        &self,
        expected: &ClaimAllocation,
        retry: bool,
        clock: impl FnOnce() -> i64 + Send + 'static,
        checkpoint: AllocationCheckpoint,
    ) -> Result<bool> {
        let expected = expected.clone();
        self.call(move |db| {
            let tx = db
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let found = exact(&tx, &expected)?;
            authority(&tx, &found.authorization, &found.observation)?;
            if found.phase != AllocationPhase::Receipted {
                return corrupt();
            }
            let admitted = if retry {
                let now = clock();
                if now < 0 {
                    return Err(StoreError::InvalidContext);
                }
                missing_retry::admissible(&tx, found.observation.job_id, now)?
            } else {
                if cancellations::requested(&tx, found.observation.job_id)? {
                    return Err(StoreError::Cancelled);
                }
                true
            };
            if !admitted {
                tx.commit()?;
                return Ok(false);
            }
            tx.execute(
                "UPDATE allocation_intents SET phase=2 WHERE allocation_id=?1",
                [found.id],
            )?;
            // Remove its provisional capacity reservation before the normal claim replaces it.
            let admitted = begin_claim_in(&tx, &found.intent()?, None, db.limits)?;
            if !admitted {
                return Err(StoreError::CorruptState);
            }
            checkpoint("claim_allocation_attach_before_commit")?;
            tx.commit()?;
            checkpoint("claim_allocation_attach_after_commit")?;
            Ok(true)
        })
    }
    pub fn retire_claim_allocation(
        &self,
        expected: &ClaimAllocation,
        checkpoint: AllocationCheckpoint,
    ) -> Result<ClaimAllocation> {
        let expected = expected.clone();
        self.call(move |db| {
            let tx = db
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let mut found = exact(&tx, &expected)?;
            if found.phase != AllocationPhase::Receipted {
                return corrupt();
            }
            if load_claim(
                &tx,
                found.observation.job_id,
                found.observation.file_index as usize,
            )?
            .is_some()
            {
                return corrupt();
            }
            tx.execute(
                "UPDATE allocation_intents SET phase=3 WHERE allocation_id=?1",
                [found.id],
            )?;
            checkpoint("claim_allocation_retiring_before_commit")?;
            tx.commit()?;
            checkpoint("claim_allocation_retiring_after_commit")?;
            found.phase = AllocationPhase::Retiring;
            Ok(found)
        })
    }
    /// Trusted exited-child proof: Retiring removed+synced, or Prepared with
    /// an explicit no-create-attempted negative receipt. Never use for timeouts,
    /// EIO, EEXIST or unknown outcomes.
    pub fn finish_claim_allocation_retirement(
        &self,
        expected: &ClaimAllocation,
        proof: ClaimAllocationRetirement,
        checkpoint: AllocationCheckpoint,
    ) -> Result<()> {
        let expected = expected.clone();
        self.call(move |db| {
            let tx = db
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let found = exact(&tx, &expected)?;
            let proven = matches!(
                (found.phase, proof),
                (
                    AllocationPhase::Prepared,
                    ClaimAllocationRetirement::NoCreate
                ) | (
                    AllocationPhase::Retiring,
                    ClaimAllocationRetirement::RemovedAndSynced
                )
            );
            if !proven
                || load_claim(
                    &tx,
                    found.observation.job_id,
                    found.observation.file_index as usize,
                )?
                .is_some()
            {
                return corrupt();
            }
            tx.execute(
                "DELETE FROM allocation_intents WHERE allocation_id=?1",
                [found.id],
            )?;
            if proof == ClaimAllocationRetirement::RemovedAndSynced {
                checkpoint("claim_allocation_retirement_before_commit")?;
            }
            tx.commit()?;
            if proof == ClaimAllocationRetirement::RemovedAndSynced {
                checkpoint("claim_allocation_retirement_after_commit")?;
            }
            Ok(())
        })
    }
}

impl Store {
    /// Startup-only batch attachment after fresh, guarded positive observations.
    /// Promoting the complete job batch before normal intent insertion avoids
    /// treating a sibling's same-batch receipt as permission-blocking uncertainty.
    /// Any absent, changed, Prepared or Retiring sibling keeps the job fenced.
    pub fn attach_recovered_claims(
        &self,
        records: &[ClaimAllocation],
        clock: impl FnOnce() -> i64 + Send + 'static,
        checkpoint: AllocationCheckpoint,
    ) -> Result<bool> {
        let records = records.to_vec();
        self.call(move |db| {
            let first = records.first().ok_or(StoreError::InvalidContext)?;
            let job = first.observation.job_id;
            let tx = db
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let mut ids = std::collections::BTreeSet::new();
            for expected in &records {
                let found = exact(&tx, expected)?;
                authority(&tx, &found.authorization, &found.observation)?;
                if found.observation.job_id != job
                    || found.phase != AllocationPhase::Receipted
                    || !ids.insert(found.id)
                {
                    return corrupt();
                }
            }
            let now = clock();
            if now < 0 {
                return Err(StoreError::InvalidContext);
            }
            if !missing_retry::admissible(&tx, job, now)? {
                tx.commit()?;
                return Ok(false);
            }
            for record in &records {
                tx.execute(
                    "UPDATE allocation_intents SET phase=2 WHERE allocation_id=?1",
                    [record.id],
                )?;
            }
            if unresolved(&tx, job)? {
                return Err(StoreError::AllocationRecoveryRequired);
            }
            for record in &records {
                if !begin_claim_in(&tx, &record.intent()?, None, db.limits)? {
                    return Err(StoreError::CorruptState);
                }
            }
            let ids = ids.into_iter().collect::<Vec<_>>();
            validate_selected(&tx, &first.authorization.instance_id, Some(&ids))?;
            checkpoint("allocation_recovery_claim_attach_before_commit")?;
            tx.commit()?;
            checkpoint("allocation_recovery_claim_attach_after_commit")?;
            Ok(true)
        })
    }
}
