//! Bounded per-job materialization shared by typed validation and inspection.
//! The existing primary keys bound these queries to one job, never all history.
use super::*;

pub(super) struct Loaded {
    pub job: Accepted,
    pub manifest: Option<ManifestRecord>,
    pub transfers: Vec<Option<Transfer>>,
}

pub(super) fn claims(c: &Connection, job: i64) -> Result<Vec<(ClaimIntent, bool)>> {
    let mut statement = c.prepare("SELECT file_index,root_path,source_name,private_name,root_identity,parent_identity,area_identity,source_identity,done FROM claims WHERE job_id=?1 ORDER BY file_index")?;
    let mut rows = statement.query([job])?;
    let mut result = Vec::new();
    while let Some(row) = rows.next()? {
        let index: i64 = row.get(0)?;
        let identity = |column: usize| -> Result<ObjectIdentity> {
            ObjectIdentity::decode(&row.get::<_, String>(column)?).ok_or(StoreError::CorruptState)
        };
        result.push((
            ClaimIntent {
                job_id: job,
                file_index: usize::try_from(index).map_err(|_| StoreError::CorruptState)?,
                root_path: row.get(1)?,
                source_name: row.get(2)?,
                private_name: row.get(3)?,
                root: identity(4)?,
                parent: identity(5)?,
                area: identity(6)?,
                source: identity(7)?,
            },
            row.get(8)?,
        ));
    }
    Ok(result)
}

pub(super) fn transfers(c: &Connection, job: &Accepted) -> Result<Vec<Option<Transfer>>> {
    // Same latest-attempt rule as load_transfer; GROUP BY streams the job's
    // (job_id,file_index,attempt) primary-key range once, including old attempts.
    // CROSS JOIN fixes latest as the outer loop so each selected attempt uses
    // the complete existing primary key, without an automatic temporary index.
    let mut statement = c.prepare("SELECT t.file_index,t.attempt,t.destination_root,t.relative_name,t.root_identity,t.area_identity,t.parent_identity,t.staging_directory_identity,t.stage_identity,t.sha256,t.phase FROM (SELECT file_index,max(attempt) AS attempt FROM transfers WHERE job_id=?1 GROUP BY file_index) latest CROSS JOIN transfers t WHERE t.job_id=?1 AND t.file_index=latest.file_index AND t.attempt=latest.attempt ORDER BY t.file_index")?;
    let mut rows = statement.query([job.job_id])?;
    let mut result: Vec<_> = (0..job.recording.submission().files().len())
        .map(|_| None)
        .collect();
    let component = job.recording.submission().destination_component(job.job_id);
    while let Some(row) = rows.next()? {
        let index: i64 = row.get(0)?;
        let index = usize::try_from(index).map_err(|_| StoreError::CorruptState)?;
        let identity = |column: usize| -> Result<ObjectIdentity> {
            ObjectIdentity::decode(&row.get::<_, String>(column)?).ok_or(StoreError::CorruptState)
        };
        let transfer = Transfer {
            job_id: job.job_id,
            recording_directory: component.clone(),
            file_index: index,
            attempt: row.get(1)?,
            destination_root: row.get(2)?,
            relative_name: row.get(3)?,
            root: identity(4)?,
            area: identity(5)?,
            parent: identity(6)?,
            staging_directory: identity(7)?,
            stage: identity(8)?,
            sha256: row.get(9)?,
            phase: TransferPhase::decode(row.get(10)?).ok_or(StoreError::CorruptState)?,
        };
        let slot = result.get_mut(index).ok_or(StoreError::CorruptState)?;
        if slot.is_some() {
            return Err(StoreError::CorruptState);
        }
        *slot = Some(transfer);
    }
    Ok(result)
}
