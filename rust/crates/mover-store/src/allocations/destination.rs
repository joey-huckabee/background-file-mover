//! Destination allocations: short writer commands, no filesystem access.
use super::*;

fn read(c: &Connection, id: i64) -> Result<AllocationRecord> {
    c.query_row(
        "SELECT authorization,observation,phase,receipt FROM allocation_intents \
         WHERE allocation_id=?1 AND kind!=0",
        [id],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        },
    )
    .map_err(StoreError::from)
    .and_then(|(a, o, p, r)| {
        if o.starts_with("P1;") {
            return Err(StoreError::AllocationRecoveryRequired);
        }
        Ok(AllocationRecord {
            id,
            authorization: AllocationAuthorization::decode(&a)?,
            observation: AllocationObservation::decode(&o)?,
            phase: match p {
                0 => AllocationPhase::Prepared,
                1 => AllocationPhase::Receipted,
                2 => AllocationPhase::Attached,
                _ => return corrupt(),
            },
            receipt: r.as_deref().map(AllocationReceipt::decode).transpose()?,
        })
    })
}
fn exact(c: &Connection, record: &AllocationRecord) -> Result<()> {
    if read(c, record.id)? != *record {
        return corrupt();
    }
    custody::require_normal_effects(c, record.observation.job_id)?;
    Ok(())
}
pub(crate) fn promote(
    c: &Connection,
    job: i64,
    records: &[AllocationRecord],
    manifest: bool,
) -> Result<()> {
    let mut ids = std::collections::BTreeSet::new();
    for record in records {
        let mut current = read(c, record.id)?;
        let attached = current.phase == AllocationPhase::Attached;
        if attached {
            // Only a shared layout directory can be attached by another file.
            // A consumed payload/manifest receipt is never fresh authority.
            if current.observation.kind != AllocationKind::Directory {
                return Err(StoreError::AllocationRecoveryRequired);
            }
            current.phase = AllocationPhase::Receipted;
        }
        if current != *record {
            return corrupt();
        }
        if record.observation.job_id != job
            || record.phase != AllocationPhase::Receipted
            || !ids.insert(record.id)
            || (record.observation.kind == AllocationKind::Manifest) != manifest
        {
            return corrupt();
        }
        if !attached {
            c.execute(
                "UPDATE allocation_intents SET phase=2 WHERE allocation_id=?1",
                [record.id],
            )?;
        }
    }
    Ok(())
}
pub(crate) fn validate_attached(c: &Connection, records: &[AllocationRecord]) -> Result<()> {
    if let Some(record) = records.first() {
        let ids = records.iter().map(|r| r.id).collect::<Vec<_>>();
        // One indexed selection; directory ancestry is built once for the job,
        // not once per newly attached layout component.
        validate_selected(c, &record.authorization.instance_id, Some(&ids))?;
    }
    Ok(())
}
impl Store {
    pub fn prepare_destination_allocation(
        &self,
        authorization: AllocationAuthorization,
        observation: AllocationObservation,
        checkpoint: AllocationCheckpoint,
    ) -> Result<AllocationRecord> {
        self.prepare_destination_allocation_mode(authorization, observation, checkpoint, false)
    }
    fn prepare_destination_allocation_mode(
        &self,
        authorization: AllocationAuthorization,
        observation: AllocationObservation,
        checkpoint: AllocationCheckpoint,
        recovery: bool,
    ) -> Result<AllocationRecord> {
        self.call(move |db| {
            let boot_fenced = !recovery && db.boot_allocation_fenced(observation.job_id)?;
            // Replace this file's optional in-memory hold with its durable
            // payload reservation. CLI first attempts may have no hold at all.
            let pending = if observation.kind == AllocationKind::Payload {
                db.pending_bytes(Some((observation.job_id, observation.file_index as usize)))
            } else {
                0
            };
            let tx = db
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            custody::require_normal_effects(&tx, observation.job_id)?;
            if boot_fenced {
                return Err(StoreError::AllocationRecoveryRequired);
            }
            if observation.kind == AllocationKind::Claim {
                return corrupt();
            }
            authorization.encode()?;
            observation.encode()?;
            let ready: bool = tx.query_row(
                "SELECT group_by_generator=0 AND file_count=(SELECT count(*) FROM claims \
                 WHERE job_id=?1 AND done=1) FROM jobs WHERE job_id=?1",
                [observation.job_id],
                |r| r.get(0),
            )?;
            if !ready {
                return Err(StoreError::InvalidContext);
            }
            if cancellations::requested(&tx, observation.job_id)? {
                return Err(StoreError::Cancelled);
            }
            let prior: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM allocation_intents WHERE job_id=?1 AND kind=?2 \
                 AND file_index=?3 AND attempt=?4 AND relative_path=?5)",
                params![
                    observation.job_id,
                    observation.kind as i64,
                    observation.file_index,
                    observation.attempt,
                    observation.relative_path
                ],
                |r| r.get(0),
            )?;
            if prior {
                return Err(StoreError::AllocationRecoveryRequired);
            }
            match observation.kind {
                AllocationKind::Payload => {
                    if let Some((_, bytes)) = db.limits {
                        let claim =
                            load_claim(&tx, observation.job_id, observation.file_index as usize)?
                                .ok_or(StoreError::CorruptState)?
                                .0;
                        check_retained_bytes(&tx, claim.source.size, bytes, true, pending)?;
                    }
                    match load_transfer(&tx, observation.job_id, observation.file_index as usize)? {
                        None if observation.attempt == 1 => (),
                        Some(t)
                            if t.phase == TransferPhase::Intent
                                && observation.attempt == t.attempt + 1 => {}
                        _ => return Err(StoreError::InvalidContext),
                    }
                }
                AllocationKind::Manifest => {
                    let anchor = load_transfer(&tx, observation.job_id, 0)?
                        .ok_or(StoreError::InvalidContext)?;
                    if anchor.phase != TransferPhase::Published
                        || anchor.attempt != observation.attempt
                    {
                        return Err(StoreError::InvalidContext);
                    }
                    if !load_manifest(&tx, observation.job_id)?.is_some_and(|m| m.phase == 0) {
                        return Err(StoreError::InvalidContext);
                    }
                }
                _ => (),
            }
            let instance: String = tx.query_row(
                "SELECT value FROM metadata WHERE key='instance_id'",
                [],
                |r| r.get(0),
            )?;
            if instance != authorization.instance_id {
                return Err(StoreError::InvalidContext);
            }
            let id: i64 =
                tx.query_row("SELECT next_id FROM allocation_sequence", [], |r| r.get(0))?;
            let next = id
                .checked_add(1)
                .filter(|_| id > 0)
                .ok_or(StoreError::CorruptState)?;
            tx.execute("UPDATE allocation_sequence SET next_id=?1", [next])?;
            tx.execute(
                "INSERT INTO allocation_intents VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,0,NULL)",
                params![
                    id,
                    observation.job_id,
                    observation.kind as i64,
                    observation.file_index,
                    observation.attempt,
                    observation.root_path,
                    observation.relative_path,
                    authorization.encode()?,
                    observation.encode()?
                ],
            )?;
            validate_one(&tx, &instance, id)?;
            checkpoint(allocation_checkpoint(
                observation.kind,
                &observation.relative_path,
                AllocationBoundary::PrepareBeforeCommit,
            ))?;
            tx.commit()?;
            checkpoint(allocation_checkpoint(
                observation.kind,
                &observation.relative_path,
                AllocationBoundary::PrepareAfterCommit,
            ))?;
            // Its durable reservation replaces this file's in-memory hold.
            if observation.kind == AllocationKind::Payload {
                db.pending
                    .remove(&(observation.job_id, observation.file_index as usize));
            }
            Ok(AllocationRecord {
                id,
                authorization,
                observation,
                phase: AllocationPhase::Prepared,
                receipt: None,
            })
        })
    }
    /// Acknowledged NoCreate from the current authenticated allocation child.
    /// Never inferred from a timeout, lost reply, EIO or a negative lookup.
    /// Retires only Prepared metadata; no filesystem removal or ID reuse.
    pub fn retire_destination_allocation_no_create(
        &self,
        record: &AllocationRecord,
        checkpoint: AllocationCheckpoint,
    ) -> Result<()> {
        let record = record.clone();
        self.call(move |db| {
            let tx = db
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            exact(&tx, &record)?;
            if record.phase != AllocationPhase::Prepared
                || record.receipt.is_some()
                || record.observation.kind == AllocationKind::Claim
            {
                return Err(StoreError::InvalidContext);
            }
            tx.execute(
                "DELETE FROM allocation_intents WHERE allocation_id=?1",
                [record.id],
            )?;
            checkpoint("destination_allocation_no_create_before_commit")?;
            tx.commit()?;
            checkpoint("destination_allocation_no_create_after_commit")?;
            Ok(())
        })
    }
    /// Startup continuation only: caller holds fresh custody and has observed
    /// every pending object for the job before any create. Historical Attached
    /// receipts never authorize another allocation. No name-based adoption.
    pub fn resume_destination_allocation(
        &self,
        authorization: AllocationAuthorization,
        observation: AllocationObservation,
        checkpoint: AllocationCheckpoint,
    ) -> Result<AllocationRecord> {
        authorization.encode()?;
        observation.encode()?;
        let auth = authorization.clone();
        let obs = observation.clone();
        let prior = self.call(move |db| {
            let limits = db.limits;
            let pending = db.pending_bytes(None);
            let tx = db
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let c = &tx;
            custody::require_normal_effects(c, obs.job_id)?;
            if cancellations::requested(c, obs.job_id)? {
                return Err(StoreError::Cancelled);
            }
            let id = c
                .query_row(
                    "SELECT allocation_id FROM allocation_intents WHERE job_id=?1 AND kind=?2 \
                 AND file_index=?3 AND attempt=?4 AND relative_path=?5",
                    params![
                        obs.job_id,
                        obs.kind as i64,
                        obs.file_index,
                        obs.attempt,
                        obs.relative_path
                    ],
                    |r| r.get::<_, i64>(0),
                )
                .optional()?;
            let Some(id) = id else { return Ok(None) };
            let record = read(c, id)?;
            if record.observation.kind == AllocationKind::Payload
                && let Some((_, bytes)) = limits
            {
                check_retained_bytes(c, 0, bytes, true, pending)?;
            }
            if !matches!(
                record.phase,
                AllocationPhase::Prepared | AllocationPhase::Receipted
            ) || !same_allocation_scope(&record.observation, &obs)
                || record.authorization.instance_id != auth.instance_id
                || record.authorization.binding != auth.binding
                || record.authorization.scope_pin != auth.scope_pin
            {
                return Err(StoreError::AllocationRecoveryRequired);
            }
            tx.commit()?;
            Ok(Some(record))
        })?;
        match prior {
            Some(record) => Ok(record),
            None => self.prepare_destination_allocation_mode(
                authorization,
                observation,
                checkpoint,
                true,
            ),
        }
    }
    pub fn receipt_destination_allocation(
        &self,
        record: &AllocationRecord,
        receipt: AllocationReceipt,
        checkpoint: AllocationCheckpoint,
    ) -> Result<AllocationRecord> {
        let record = record.clone();
        self.call(move |db| {
            let tx = db
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            exact(&tx, &record)?;
            if record.phase != AllocationPhase::Prepared {
                return corrupt();
            }
            tx.execute(
                "UPDATE allocation_intents SET phase=1,receipt=?2 WHERE allocation_id=?1",
                params![record.id, receipt.encode()?],
            )?;
            validate_one(&tx, &record.authorization.instance_id, record.id)?;
            checkpoint(allocation_checkpoint(
                record.observation.kind,
                &record.observation.relative_path,
                AllocationBoundary::ReceiptBeforeCommit,
            ))?;
            tx.commit()?;
            checkpoint(allocation_checkpoint(
                record.observation.kind,
                &record.observation.relative_path,
                AllocationBoundary::ReceiptAfterCommit,
            ))?;
            Ok(AllocationRecord {
                phase: AllocationPhase::Receipted,
                receipt: Some(receipt),
                ..record
            })
        })
    }
    pub fn save_allocated_transfer(
        &self,
        transfer: &Transfer,
        records: &[AllocationRecord],
    ) -> Result<()> {
        if !records.iter().any(|r| {
            r.observation.kind == AllocationKind::Payload
                && r.observation.job_id == transfer.job_id
                && r.observation.file_index == transfer.file_index as i64
                && r.observation.attempt == transfer.attempt
        }) {
            return Err(StoreError::InvalidContext);
        }
        let t = transfer.clone();
        let records = records.to_vec();
        self.call(move |db| {
            db.save_transfer_allocations(&t, &records)?;
            db.pending.remove(&(t.job_id, t.file_index));
            Ok(())
        })
    }
    pub fn save_allocated_manifest(
        &self,
        manifest: &ManifestRecord,
        records: &[AllocationRecord],
    ) -> Result<()> {
        if !records.iter().any(|r| {
            r.observation.kind == AllocationKind::Manifest
                && r.observation.job_id == manifest.job_id
        }) {
            return Err(StoreError::InvalidContext);
        }
        let m = manifest.clone();
        let records = records.to_vec();
        self.call(move |db| db.save_manifest_allocations(&m, &records))
    }
}

impl Store {
    /// Shared layout may be provisioned/legacy, but a Prepared new inode is not usable.
    pub fn validate_destination_directory(
        &self,
        job: i64,
        relative: &str,
        object: &ObjectIdentity,
    ) -> Result<Option<AllocationRecord>> {
        let relative = relative.to_owned();
        let object = object.clone();
        self.call(move |db| {
            custody::require_normal_effects(&db.connection, job)?;
            let id = db
                .connection
                .query_row(
                    "SELECT allocation_id FROM allocation_intents WHERE job_id=?1 AND kind=1 \
                 AND relative_path=?2",
                    params![job, relative],
                    |r| r.get::<_, i64>(0),
                )
                .optional()?;
            if let Some(id) = id {
                let row = read(&db.connection, id)?;
                let receipt = row
                    .receipt
                    .as_ref()
                    .ok_or(StoreError::AllocationRecoveryRequired)?;
                if (
                    receipt.object.device,
                    receipt.object.inode,
                    receipt.object.uid,
                ) != (object.device, object.inode, object.uid)
                {
                    return corrupt();
                }
                return Ok(Some(row));
            }
            Ok(None)
        })
    }
}

/// A normal fact cannot authorize effects on a merely Prepared inode, even
/// through the legacy save API. Other parallel files' disjoint rows may proceed.
pub(crate) fn guard_transfer(
    c: &Connection,
    t: &Transfer,
    records: &[AllocationRecord],
) -> Result<()> {
    if !records.is_empty() && load_transfer(c, t.job_id, t.file_index)?.is_none() {
        let stable = |o: &ObjectIdentity| (o.device, o.inode, o.uid);
        let directory = |path: &str, wanted: Option<&ObjectIdentity>| {
            records.iter().any(|r| {
                r.observation.kind == AllocationKind::Directory
                    && r.observation.relative_path == path
                    && r.receipt.as_ref().is_some_and(|proof| {
                        wanted.is_none_or(|o| stable(&proof.object) == stable(o))
                    })
            })
        };
        let staging = if t.file_index == 0 {
            format!("{}/.staging", t.recording_directory)
        } else {
            format!("{}/.staging/{}", t.recording_directory, t.file_index)
        };
        if !directory(&staging, Some(&t.staging_directory)) {
            return Err(StoreError::AllocationRecoveryRequired);
        }
        if t.file_index == 0 {
            if !directory(&t.recording_directory, Some(&t.area)) {
                return Err(StoreError::AllocationRecoveryRequired);
            }
            let parts = t.relative_name.split('/').collect::<Vec<_>>();
            let mut parent = t.recording_directory.clone();
            for part in &parts[..parts.len() - 1] {
                parent.push('/');
                parent.push_str(part);
                if !directory(&parent, None) {
                    return Err(StoreError::AllocationRecoveryRequired);
                }
            }
        }
    }
    let mut q = c.prepare(
        "SELECT allocation_id,kind,file_index,attempt,relative_path FROM allocation_intents \
         WHERE job_id=?1 AND kind IN (1,2) AND phase IN (0,1)",
    )?;
    let mut rows = q.query([t.job_id])?;
    let stage = if t.file_index == 0 {
        format!("{}/.staging", t.recording_directory)
    } else {
        format!("{}/.staging/{}", t.recording_directory, t.file_index)
    };
    let name = format!("{}/{}", t.recording_directory, t.relative_name);
    let mut required = std::collections::BTreeSet::new();
    while let Some(r) = rows.next()? {
        let id: i64 = r.get(0)?;
        let kind: i64 = r.get(1)?;
        let path: String = r.get(4)?;
        let matches = if kind == 2 {
            r.get::<_, i64>(2)? == t.file_index as i64 && r.get::<_, i64>(3)? == t.attempt
        } else {
            path == t.recording_directory
                || path == stage
                || stage.starts_with(&(path.clone() + "/"))
                || name.starts_with(&(path + "/"))
        };
        if matches {
            required.insert(id);
        }
    }
    let mut supplied = std::collections::BTreeSet::new();
    for record in records {
        let o = &record.observation;
        let needed = if o.kind == AllocationKind::Payload {
            o.file_index == t.file_index as i64 && o.attempt == t.attempt
        } else if o.kind == AllocationKind::Directory {
            o.relative_path == t.recording_directory
                || o.relative_path == stage
                || stage.starts_with(&(o.relative_path.clone() + "/"))
                || name.starts_with(&(o.relative_path.clone() + "/"))
        } else {
            false
        };
        if !needed {
            return Err(StoreError::InvalidContext);
        }
        if read(c, record.id)?.phase != AllocationPhase::Attached {
            supplied.insert(record.id);
        }
    }
    if required != supplied {
        return Err(StoreError::AllocationRecoveryRequired);
    }
    Ok(())
}
pub(crate) fn guard_manifest(
    c: &Connection,
    m: &ManifestRecord,
    records: &[AllocationRecord],
) -> Result<()> {
    let ids = c
        .prepare(
            "SELECT allocation_id FROM allocation_intents \
        WHERE job_id=?1 AND kind=3 AND phase IN (0,1)",
        )?
        .query_map([m.job_id], |r| r.get::<_, i64>(0))?
        .collect::<std::result::Result<std::collections::BTreeSet<_>, _>>()?;
    if ids != records.iter().map(|r| r.id).collect() {
        return Err(StoreError::AllocationRecoveryRequired);
    }
    Ok(())
}
