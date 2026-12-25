//! Bounded read snapshots, not effect permits. Immutable custody facts are
//! returned together so workers do not queue each indexed lookup separately.
use super::*;

pub const KNOWN_DIRECTORY_LIMIT: usize = 16;
pub struct ClaimStartState {
    pub job: Accepted,
    pub claim: Option<(ClaimIntent, bool)>,
    pub allocation_exists: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KnownAllocationDirectory {
    pub job_id: i64,
    pub relative_path: String,
    pub object: ObjectIdentity,
    pub mode: u32,
}
pub struct DeliveryFileState {
    pub cancelled: bool,
    pub claim: Option<(ClaimIntent, bool)>,
    pub transfer: Option<Transfer>,
    pub anchor: Option<Transfer>,
    pub directories: Vec<KnownAllocationDirectory>,
}
impl Store {
    /// Normal deletion's claim snapshot, never an independent removal permit.
    /// The caller still needs the confirmed pass and source-custody validation.
    /// Inspection uses `claim_intent` and remains available for marked jobs.
    pub fn retained_deletion_claim(
        &self,
        job: i64,
        index: usize,
    ) -> Result<Option<(ClaimIntent, bool)>> {
        self.call(move |db| {
            custody::require_normal_effects(&db.connection, job)?;
            load_claim(&db.connection, job, index)
        })
    }

    /// Read-only owner snapshot; prepare/attach repeat admission transactionally.
    pub fn claim_start_state(&self, job: i64, index: usize) -> Result<Option<ClaimStartState>> {
        self.call(move |db| {
            let c = &db.connection;
            custody::require_normal_effects(c, job)?;
            if allocations::unresolved(c, job)? {
                return Err(StoreError::AllocationRecoveryRequired);
            }
            let Some(job) = load(c, job)? else {
                return Ok(None);
            };
            if index >= job.recording.submission().files().len() {
                return Err(StoreError::InvalidContext);
            }
            let claim = load_claim(c, job.job_id, index)?;
            let allocation_exists = claim.is_none()
                && c.query_row(
                    "SELECT EXISTS(SELECT 1 FROM allocation_intents \
                 WHERE job_id=?1 AND kind=0 AND file_index=?2)",
                    params![job.job_id, index as i64],
                    |r| r.get::<_, bool>(0),
                )?;
            Ok(Some(ClaimStartState {
                job,
                claim,
                allocation_exists,
            }))
        })
    }
    /// One owner turn for cancellation, file custody, current attempt and the
    /// optional anchor. Cache only bounded Attached directory receipts: a
    /// merely Prepared/Receipted row must still use the live writer protocol.
    pub fn delivery_file_state(
        &self,
        job: i64,
        index: usize,
        paths: Vec<String>,
    ) -> Result<DeliveryFileState> {
        if paths.len() > KNOWN_DIRECTORY_LIMIT
            || paths.iter().any(|p| p.is_empty() || p.len() > 8192)
        {
            return Err(StoreError::InvalidContext);
        }
        self.call(move |db| {
            let c = &db.connection;
            custody::require_normal_effects(c, job)?;
            let cancelled = cancellations::requested(c, job)?;
            let claim = load_claim(c, job, index)?;
            let transfer = load_transfer(c, job, index)?;
            let anchor = if index > 0 && transfer.is_none() {
                load_transfer(c, job, 0)?
            } else {
                None
            };
            let mut directories = Vec::new();
            if !cancelled && index > 0 && transfer.is_none() {
                let mut q = c.prepare(
                    "SELECT receipt FROM allocation_intents WHERE job_id=?1 \
                     AND kind=1 AND file_index=-1 AND attempt=0 AND relative_path=?2 AND phase=2",
                )?;
                for relative_path in paths {
                    let proof = q
                        .query_row(params![job, relative_path], |r| r.get::<_, String>(0))
                        .optional()?;
                    if let Some(proof) = proof {
                        let proof = allocations::AllocationReceipt::decode(&proof)?;
                        directories.push(KnownAllocationDirectory {
                            job_id: job,
                            relative_path,
                            object: proof.object,
                            mode: proof.mode,
                        });
                    }
                }
            }
            Ok(DeliveryFileState {
                cancelled,
                claim,
                transfer,
                anchor,
                directories,
            })
        })
    }
}
