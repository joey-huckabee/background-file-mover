use super::*;

/// Conservative database reservations, not physical usage or custody evidence.
pub struct RetentionSnapshot {
    pub job_id: Option<i64>,
    pub jobs: u64,
    pub committed_jobs: u64,
    pub source_claims: u64,
    pub confirmed_claims: u64,
    pub unmeasured_files: u64,
    pub source_reserved_bytes: u128,
    pub destination_reserved_bytes: u128,
    pub destination_attempts_by_phase: [u64; 5],
    pub configured_limits: Option<(u64, u64)>,
}
pub(crate) fn reserved_bytes(c: &Connection, destination: bool, id: Option<i64>) -> Result<u128> {
    reserved_bytes_checked(c, destination, id, &|| Ok(()))
}
fn reserved_bytes_checked(
    c: &Connection,
    destination: bool,
    id: Option<i64>,
    check: &impl Fn() -> Result<()>,
) -> Result<u128> {
    let sql = if destination {
        // Deliberately deleted destination attempts no longer occupy space.
        "SELECT c.source_identity FROM transfers t JOIN claims c ON c.job_id=t.job_id AND c.file_index=t.file_index WHERE (?1 IS NULL OR t.job_id=?1) AND NOT EXISTS(\
         SELECT 1 FROM destination_deletion_targets d WHERE d.job_id=t.job_id AND d.file_index=t.file_index \
         AND d.attempt=t.attempt AND d.kind IN ('UnfinishedDestinationStaging','UnfinishedDestinationPayload') AND d.state='Deleted')"
    } else {
        // Deliberately deleted retained copies no longer occupy source space.
        "SELECT c.source_identity FROM claims c WHERE (?1 IS NULL OR c.job_id=?1) AND NOT EXISTS(\
         SELECT 1 FROM deletion_targets d WHERE d.job_id=c.job_id AND d.file_index=c.file_index \
         AND d.kind='RetainedSource' AND d.state='Deleted') AND NOT EXISTS(\
         SELECT 1 FROM source_cleanups s WHERE s.job_id=c.job_id AND s.file_index=c.file_index \
         AND s.state='Removed')"
    };
    let mut s = c.prepare(sql)?;
    let mut total = 0_u128;
    for row in s.query_map([id], |r| r.get::<_, String>(0))? {
        check()?;
        let size = ObjectIdentity::decode(&row?)
            .ok_or(StoreError::CorruptState)?
            .size;
        total = total
            .checked_add(u128::from(size))
            .ok_or(StoreError::CorruptState)?;
    }
    if destination {
        let mut pending = c.prepare(concat!(
            "SELECT c.source_identity FROM allocation_intents a JOIN claims c ",
            "ON c.job_id=a.job_id AND c.file_index=a.file_index ",
            "WHERE a.kind=2 AND a.phase IN (0,1) AND (?1 IS NULL OR a.job_id=?1)"
        ))?;
        for row in pending.query_map([id], |r| r.get::<_, String>(0))? {
            check()?;
            let size = ObjectIdentity::decode(&row?)
                .ok_or(StoreError::CorruptState)?
                .size;
            total = total
                .checked_add(u128::from(size))
                .ok_or(StoreError::CorruptState)?;
        }
    } else {
        let mut pending = c.prepare(concat!(
            "SELECT observation FROM allocation_intents WHERE kind=0 AND phase IN (0,1,3) ",
            "AND (?1 IS NULL OR job_id=?1)"
        ))?;
        for row in pending.query_map([id], |r| r.get::<_, String>(0))? {
            check()?;
            let observation = allocations::AllocationObservation::decode(&row?)?;
            let source = observation.source.ok_or(StoreError::CorruptState)?;
            total = total
                .checked_add(u128::from(source.size))
                .ok_or(StoreError::CorruptState)?;
        }
    }
    Ok(total)
}
impl Store {
    /// Stream a constant-sized report from one read transaction. No FS effects.
    pub fn retention(&self, id: Option<i64>) -> Result<Option<RetentionSnapshot>> {
        self.call(move |db| {
            let tx = db.connection.transaction()?;
            let result = snapshot_in(&tx, db.limits, id, &|| Ok(()))?;
            tx.commit()?;
            Ok(result)
        })
    }
}

/// Shared SQL only; command callers retain their own transaction/authorization.
pub(super) fn snapshot_in(
    tx: &Connection,
    limits: Option<(u64, u64)>,
    id: Option<i64>,
    check: &impl Fn() -> Result<()>,
) -> Result<Option<RetentionSnapshot>> {
    let count = |sql: &str| -> Result<u64> {
        check()?;
        let n: i64 = tx.query_row(sql, [id], |r| r.get(0))?;
        u64::try_from(n).map_err(|_| StoreError::CorruptState)
    };
    let jobs = count("SELECT count(*) FROM jobs WHERE (?1 IS NULL OR job_id=?1)")?;
    if id.is_some() && jobs == 0 {
        return Ok(None);
    }
    let committed_jobs =
        count("SELECT count(*) FROM manifests WHERE phase=4 AND (?1 IS NULL OR job_id=?1)")?;
    let source_claims = count("SELECT count(*) FROM claims WHERE (?1 IS NULL OR job_id=?1)")?;
    let confirmed_claims =
        count("SELECT count(*) FROM claims WHERE done=1 AND (?1 IS NULL OR job_id=?1)")?;
    let unmeasured_files = count(
        "SELECT count(*) FROM files f LEFT JOIN claims c ON c.job_id=f.job_id AND c.file_index=f.file_index WHERE c.job_id IS NULL AND (?1 IS NULL OR f.job_id=?1)",
    )?;
    let source_reserved_bytes = reserved_bytes_checked(tx, false, id, check)?;
    let destination_reserved_bytes = reserved_bytes_checked(tx, true, id, check)?;
    let mut destination_attempts_by_phase = [0; 5];
    {
        let mut s=tx.prepare("SELECT phase,count(*) FROM transfers t WHERE (?1 IS NULL OR job_id=?1) AND NOT EXISTS(SELECT 1 FROM destination_deletion_targets d WHERE d.job_id=t.job_id AND d.file_index=t.file_index AND d.attempt=t.attempt AND d.kind IN ('UnfinishedDestinationStaging','UnfinishedDestinationPayload') AND d.state='Deleted') GROUP BY phase")?;
        for row in s.query_map([id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))? {
            check()?;
            let (phase, n) = row?;
            let slot = usize::try_from(phase)
                .ok()
                .and_then(|i| destination_attempts_by_phase.get_mut(i))
                .ok_or(StoreError::CorruptState)?;
            *slot = u64::try_from(n).map_err(|_| StoreError::CorruptState)?;
        }
    }
    Ok(Some(RetentionSnapshot {
        job_id: id,
        jobs,
        committed_jobs,
        source_claims,
        confirmed_claims,
        unmeasured_files,
        source_reserved_bytes,
        destination_reserved_bytes,
        destination_attempts_by_phase,
        configured_limits: limits,
    }))
}
