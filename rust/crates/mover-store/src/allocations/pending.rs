//! Existing journal facts only. Paging neither observes nor authorizes an effect.
use super::*;

pub const PENDING_PAGE_LIMIT: u32 = 64;
// Three bounded index ranges. A global ORDER BY/LIMIT after phase filtering
// alone could visit/sort every pending row, or scan all Attached history.
pub(super) const PAGE_SQL: &str = concat!(
    "SELECT allocation_id FROM (",
    "SELECT allocation_id FROM (SELECT allocation_id FROM allocation_intents ",
    "INDEXED BY allocation_pending WHERE phase=0 AND allocation_id>?1 ",
    "ORDER BY allocation_id LIMIT ?2) UNION ALL ",
    "SELECT allocation_id FROM (SELECT allocation_id FROM allocation_intents ",
    "INDEXED BY allocation_pending WHERE phase=1 AND allocation_id>?1 ",
    "ORDER BY allocation_id LIMIT ?2) UNION ALL ",
    "SELECT allocation_id FROM (SELECT allocation_id FROM allocation_intents ",
    "INDEXED BY allocation_pending WHERE phase=3 AND allocation_id>?1 ",
    "ORDER BY allocation_id LIMIT ?2)) ORDER BY allocation_id LIMIT ?2"
);

pub(super) fn read_record(c: &Connection, id: i64) -> Result<AllocationRecord> {
    c.query_row(
        "SELECT authorization,observation,phase,receipt FROM allocation_intents \
         WHERE allocation_id=?1",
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
    .and_then(|(authorization, observation, phase, receipt)| {
        if observation.starts_with("P1;") {
            return Err(StoreError::AllocationRecoveryRequired);
        }
        Ok(AllocationRecord {
            id,
            authorization: AllocationAuthorization::decode(&authorization)?,
            observation: AllocationObservation::decode(&observation)?,
            phase: match phase {
                0 => AllocationPhase::Prepared,
                1 => AllocationPhase::Receipted,
                2 => AllocationPhase::Attached,
                3 => AllocationPhase::Retiring,
                _ => return corrupt(),
            },
            receipt: receipt
                .as_deref()
                .map(AllocationReceipt::decode)
                .transpose()?,
        })
    })
}
pub(super) fn page(c: &Connection, after: i64, limit: u32) -> Result<Vec<AllocationRecord>> {
    if after < 0 || limit == 0 || limit > PENDING_PAGE_LIMIT {
        return Err(StoreError::InvalidContext);
    }
    let mut q = c.prepare(PAGE_SQL)?;
    let mut rows = q.query(params![after, limit])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        out.push(read_record(c, row.get(0)?)?);
    }
    Ok(out)
}
impl Store {
    /// Serialized journal page, not an effect permit. Startup is finite while
    /// admission/workers are stopped; online callers must recheck current rows.
    pub fn pending_allocation_objects(
        &self,
        after: i64,
        limit: u32,
    ) -> Result<Vec<AllocationRecord>> {
        self.call(move |db| page(&db.connection, after, limit))
    }
}
impl StateInspection {
    /// Guarded offline inspection: no writer, payload lookup, adoption or cleanup.
    /// Caller keeps InstanceGuard/worker exclusion until the inspection closes.
    pub fn pending_allocation_objects(
        &self,
        after: i64,
        limit: u32,
    ) -> Result<Vec<AllocationRecord>> {
        if self.summary.schema_version != SCHEMA_VERSION {
            return Err(StoreError::UnsupportedSchema);
        }
        page(&self.connection, after, limit)
    }
}

/// A direct child backed by a positive journal receipt or a normal custody fact.
/// This is a read-only comparison inventory, never ownership inferred from names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AllocationChild {
    pub name: String,
    pub object: ObjectIdentity,
    pub mode: Option<u32>,
}
fn stable(object: &ObjectIdentity) -> (u64, u64, u32) {
    (object.device, object.inode, object.uid)
}
fn add_child(
    children: &mut std::collections::BTreeMap<String, AllocationChild>,
    parent: &str,
    path: &str,
    object: ObjectIdentity,
    mode: Option<u32>,
) -> Result<()> {
    let prefix = format!("{parent}/");
    let Some(name) = path.strip_prefix(&prefix) else {
        return Ok(());
    };
    if name.is_empty() || name.contains('/') {
        return Ok(());
    }
    if let Some(existing) = children.get(name) {
        if stable(&existing.object) != stable(&object)
            || matches!((existing.mode, mode), (Some(a), Some(b)) if a != b)
        {
            return corrupt();
        }
        return Ok(());
    }
    children.insert(
        name.into(),
        AllocationChild {
            name: name.into(),
            object,
            mode,
        },
    );
    Ok(())
}
impl Store {
    /// Positive direct-child inventory for one pending destination directory.
    /// Attached facts may have legitimate mutable file metadata; stable identity
    /// still binds them. Unreceipted children are intentionally NOT included.
    pub fn allocation_children(&self, id: i64) -> Result<Vec<AllocationChild>> {
        self.call(move |db| {
            let c = &db.connection;
            let allocation = read_record(c, id)?;
            let o = &allocation.observation;
            if o.kind != AllocationKind::Directory {
                return Err(StoreError::InvalidContext);
            }
            let mut children = std::collections::BTreeMap::new();
            let prefix = format!("{}/", o.relative_path);
            let mut q = c.prepare(
                "SELECT observation,receipt,phase FROM allocation_intents \
                 WHERE job_id=?1 AND phase IN (1,2) \
                 AND substr(relative_path,1,length(?2))=?2 \
                 AND instr(substr(relative_path,length(?2)+1),'/')=0",
            )?;
            let mut rows = q.query(params![o.job_id, prefix])?;
            while let Some(row) = rows.next()? {
                let obs = AllocationObservation::decode(&row.get::<_, String>(0)?)?;
                let receipt = AllocationReceipt::decode(&row.get::<_, String>(1)?)?;
                let attached = row.get::<_, i64>(2)? == 2;
                add_child(
                    &mut children,
                    &o.relative_path,
                    &obs.relative_path,
                    receipt.object,
                    (!attached || obs.kind == AllocationKind::Directory).then_some(receipt.mode),
                )?;
            }
            let component = destination_component(c, o.job_id)?;
            let mut q = c.prepare(
                "SELECT file_index,attempt,stage_identity,phase,relative_name,\
                 staging_directory_identity FROM transfers WHERE job_id=?1 \
                 ORDER BY file_index,attempt",
            )?;
            let mut rows = q.query([o.job_id])?;
            while let Some(row) = rows.next()? {
                let index: i64 = row.get(0)?;
                let attempt: i64 = row.get(1)?;
                let stage = ObjectIdentity::decode(&row.get::<_, String>(2)?)
                    .ok_or(StoreError::CorruptState)?;
                let staging = if index == 0 {
                    format!("{component}/.staging")
                } else {
                    format!("{component}/.staging/{index}")
                };
                let directory = ObjectIdentity::decode(&row.get::<_, String>(5)?)
                    .ok_or(StoreError::CorruptState)?;
                add_child(
                    &mut children,
                    &o.relative_path,
                    &staging,
                    directory,
                    Some(0o700),
                )?;
                add_child(
                    &mut children,
                    &o.relative_path,
                    &format!("{staging}/{attempt}.part"),
                    stage.clone(),
                    None,
                )?;
                if row.get::<_, i64>(3)? >= TransferPhase::PublishIntent as i64 {
                    let name: String = row.get(4)?;
                    add_child(
                        &mut children,
                        &o.relative_path,
                        &format!("{component}/{name}"),
                        stage,
                        None,
                    )?;
                }
            }
            if let Some(manifest) = load_manifest(c, o.job_id)?
                && let Some(object) = manifest.object
            {
                add_child(
                    &mut children,
                    &o.relative_path,
                    &format!("{component}/.staging/COMMITTED.part"),
                    object.clone(),
                    None,
                )?;
                if manifest.phase >= 3 {
                    add_child(
                        &mut children,
                        &o.relative_path,
                        &format!("{component}/COMMITTED.json"),
                        object,
                        None,
                    )?;
                }
            }
            Ok(children.into_values().collect())
        })
    }
}

/// One finite startup pass over unresolved journal rows. At most 32 rows are
/// returned in one owner command, using three bounded 32-row index ranges.
pub struct PendingJobsPage {
    pub last: i64,
    pub through: i64,
    pub complete: bool,
    pub jobs: Vec<i64>,
    /// Preserved jobs omitted from startup continuation, not from inspection.
    pub quarantined_jobs: Vec<i64>,
}
// Keyset over unresolved journal rows only: never retained job headers or
// Attached history. A row's owning job is returned once per bounded page.
pub(super) const JOBS_PAGE_SQL: &str = concat!(
    "SELECT allocation_id,job_id FROM (",
    "SELECT allocation_id,job_id FROM (SELECT allocation_id,job_id FROM allocation_intents ",
    "INDEXED BY allocation_pending WHERE phase=0 AND allocation_id>?1 ",
    "AND allocation_id<=?2 ORDER BY allocation_id LIMIT 32) UNION ALL ",
    "SELECT allocation_id,job_id FROM (SELECT allocation_id,job_id FROM allocation_intents ",
    "INDEXED BY allocation_pending WHERE phase=1 AND allocation_id>?1 ",
    "AND allocation_id<=?2 ORDER BY allocation_id LIMIT 32) UNION ALL ",
    "SELECT allocation_id,job_id FROM (SELECT allocation_id,job_id FROM allocation_intents ",
    "INDEXED BY allocation_pending WHERE phase=3 AND allocation_id>?1 ",
    "AND allocation_id<=?2 ORDER BY allocation_id LIMIT 32)) ",
    "ORDER BY allocation_id LIMIT 32"
);

fn jobs_page(c: &Connection, after: i64, through: Option<i64>) -> Result<PendingJobsPage> {
    let through = match through {
        Some(high) if high >= after && after >= 0 => high,
        Some(_) => return Err(StoreError::InvalidContext),
        None if after >= 0 => c.query_row(
            "SELECT next_id-1 FROM allocation_sequence WHERE singleton=1",
            [],
            |r| r.get(0),
        )?,
        None => return Err(StoreError::InvalidContext),
    };
    let mut q = c.prepare(JOBS_PAGE_SQL)?;
    let rows = q
        .query_map(params![after, through], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let last = rows.last().map_or(after, |r| r.0);
    let complete = rows.len() < 32 || last >= through;
    let candidates = rows
        .into_iter()
        .map(|r| r.1)
        .collect::<std::collections::BTreeSet<_>>();
    let mut jobs = Vec::new();
    let mut quarantined_jobs = Vec::new();
    // At most 32 indexed marker reads, for unresolved rows only, in
    // this same owner turn. Never visit retained job history. Cursor
    // progress uses physical rows even when every job is quarantined.
    for job in candidates {
        if custody::marker(c, job)?.is_some() {
            quarantined_jobs.push(job);
        } else {
            jobs.push(job);
        }
    }
    Ok(PendingJobsPage {
        last,
        through,
        complete,
        jobs,
        quarantined_jobs,
    })
}

impl Store {
    pub fn has_pending_allocations(&self) -> Result<bool> {
        self.call(|db| any_pending(&db.connection))
    }
    pub fn allocation_fenced(&self, job: i64) -> Result<bool> {
        self.call(move |db| unresolved(&db.connection, job))
    }
    /// Finite startup cursor: last/through are ALLOCATION IDs, not job IDs.
    /// At most 32 unresolved rows are returned per call; no history traversal.
    pub fn pending_allocation_jobs(
        &self,
        after: i64,
        through: Option<i64>,
    ) -> Result<PendingJobsPage> {
        self.call(move |db| jobs_page(&db.connection, after, through))
    }
    /// Read-only bounded keyset page of one job's pending records. Attached
    /// layout is read separately by the direct-child inventory, not retained
    /// in a growing whole-history recovery list.
    pub fn pending_allocation_objects_for_job(
        &self,
        job: i64,
        after: i64,
        limit: u32,
    ) -> Result<Vec<AllocationRecord>> {
        self.call(move |db| {
            if after < 0 || limit == 0 || limit > PENDING_PAGE_LIMIT {
                return Err(StoreError::InvalidContext);
            }
            let c = &db.connection;
            let mut q = c.prepare(
                "SELECT allocation_id FROM allocation_intents WHERE job_id=?1 \
                 AND phase IN (0,1,3) AND allocation_id>?2 ORDER BY allocation_id LIMIT ?3",
            )?;
            let mut out = Vec::new();
            let mut rows = q.query(params![job, after, limit])?;
            while let Some(row) = rows.next()? {
                out.push(read_record(c, row.get(0)?)?)
            }
            Ok(out)
        })
    }
}

impl Store {
    /// A diagnostic/review fence is not a custody receipt. Pending journal rows
    /// are the authoritative effect gates; clearing this diagnostic cannot
    /// grant permission or remove a reservation.
    pub fn mark_allocation_fence(
        &self,
        expected: &AllocationRecord,
        reason: &'static str,
        now: i64,
    ) -> Result<()> {
        if now < 0 || reason.len() > 96 || !problems::valid_diagnostic(reason) {
            return Err(StoreError::InvalidContext);
        }
        let expected = expected.clone();
        self.call(move |db| {
            let tx = db
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let row = read_record(&tx, expected.id)?;
            if row != expected {
                return corrupt();
            }
            if row.phase == AllocationPhase::Attached {
                return Err(StoreError::InvalidContext);
            }
            let o = &row.observation;
            mark_fence_in(
                &tx,
                o.job_id,
                o.kind,
                row.id,
                reason,
                now,
                (o.file_index >= 0).then_some(o.file_index),
            )?;
            tx.commit()?;
            Ok(())
        })
    }
    /// Remove only this startup pass's review marker. Other review failures stay.
    pub fn finish_allocation_reconciliation(&self, job: i64) -> Result<()> {
        self.call(move |db| {
            let tx = db
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            custody::require_normal_effects(&tx, job)?;
            if unresolved(&tx, job)? {
                return Err(StoreError::AllocationRecoveryRequired);
            }
            tx.execute(
                "DELETE FROM delivery_failures WHERE job_id=?1 AND code='delivery_requires_review' \
                 AND EXISTS(SELECT 1 FROM job_problems WHERE job_id=?1 \
                 AND substr(diagnostic,1,11)='allocation ')",
                [job],
            )?;
            tx.execute(
                "DELETE FROM job_problems WHERE job_id=?1 \
                 AND substr(diagnostic,1,11)='allocation '",
                [job],
            )?;
            tx.commit()?;
            Ok(())
        })
    }
}

impl Store {
    /// Clear the cold-start fast-path cutoff only after no pending rows remain.
    pub fn complete_allocation_startup(&self) -> Result<()> {
        self.call(|db| {
            if !any_pending(&db.connection)? {
                db.allocation_cutoff = 0;
            }
            Ok(())
        })
    }
}

pub(super) fn mark_fence_in(
    tx: &Connection,
    job: i64,
    kind: AllocationKind,
    id: i64,
    reason: &'static str,
    now: i64,
    file: Option<i64>,
) -> Result<()> {
    custody::require_normal_effects(tx, job)?;
    let diagnostic = format!("allocation {}: {reason}; preserve objects", id);
    let stage = if kind == AllocationKind::Claim {
        "claim"
    } else {
        "delivery"
    };
    // Keep an earlier fence only for an allocation still pending for this job,
    // or an ordinary error no older than this intent. A resolved fence cannot
    // fall through to the ordinary-error time rule.
    // An unrelated stale problem must not hide the new fence. Missing timing
    // cannot establish association. This changes no authoritative effect gate.
    tx.execute(
        "INSERT INTO job_problems VALUES(?1,?2,?3,?4,?5) \
         ON CONFLICT(job_id) DO UPDATE SET stage=excluded.stage, \
         diagnostic=excluded.diagnostic,file_index=excluded.file_index, \
         recorded_at=excluded.recorded_at \
         WHERE NOT CASE WHEN substr(job_problems.diagnostic,1,11)='allocation ' \
         THEN EXISTS(SELECT 1 FROM allocation_intents prior \
           WHERE prior.allocation_id=CAST(substr(job_problems.diagnostic,12) AS INTEGER) \
           AND prior.job_id=?1 AND prior.phase!=2 \
           AND job_problems.diagnostic LIKE \
               'allocation '||prior.allocation_id||': %; preserve objects') \
         ELSE coalesce(job_problems.recorded_at >= \
           (SELECT started_at FROM allocation_problem_starts WHERE allocation_id=?6),0) END",
        params![job, stage, diagnostic, file, now, id],
    )?;
    tx.execute(
        "INSERT INTO delivery_failures VALUES(?1,3,?2,'delivery_requires_review') \
                 ON CONFLICT(job_id) DO UPDATE SET failures=3,\
                 retry_after=excluded.retry_after,code=excluded.code",
        params![job, now],
    )?;
    Ok(())
}

#[cfg(test)]
mod discovery_tests {
    use super::*;
    use rusqlite::StatementStatus;

    #[test]
    fn startup_discovery_visits_pending_rows_not_attached_history() {
        // Query-cost control only: full descriptor validation is tested through
        // Store::open elsewhere. Job IDs deliberately differ from allocation IDs.
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(
            "CREATE TABLE allocation_intents (
                allocation_id INTEGER PRIMARY KEY, job_id INTEGER, phase INTEGER);
             CREATE INDEX allocation_pending ON allocation_intents(phase,allocation_id);
             CREATE TABLE job_quarantines(job_id INTEGER PRIMARY KEY,state INTEGER);
             WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<100000)
             INSERT INTO allocation_intents SELECT x,7,2 FROM n;
             WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<75)
             INSERT INTO allocation_intents
             SELECT x+100000,1000+x,CASE x%3 WHEN 2 THEN 3 ELSE x%3 END FROM n;",
        )
        .unwrap();
        let mut after = 0;
        let mut ids = Vec::new();
        loop {
            let mut q = c.prepare(JOBS_PAGE_SQL).unwrap();
            let page = q
                .query_map(params![after, 100075], |r| r.get::<_, i64>(0))
                .unwrap()
                .collect::<std::result::Result<Vec<_>, _>>()
                .unwrap();
            assert!(page.len() <= 32);
            assert!(q.get_status(StatementStatus::VmStep) < 10000);
            assert!(q.get_status(StatementStatus::FullscanStep) < 200);
            let Some(last) = page.last() else { break };
            assert!(*last > after);
            after = *last;
            ids.extend(page);
        }
        assert_eq!(ids, (100001..=100075).collect::<Vec<_>>());
        // Whole physical pages of quarantined rows must advance, not signal
        // completion and hide ordinary jobs on a later page. Query-only rows
        // intentionally omit descriptors; Store validation is tested elsewhere.
        c.execute_batch(
            "INSERT INTO job_quarantines SELECT 1000+x,x%2 FROM \
             (WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<35) \
              SELECT x FROM n)",
        )
        .unwrap();
        let first = jobs_page(&c, 0, Some(100075)).unwrap();
        assert!(first.jobs.is_empty());
        assert_eq!(first.quarantined_jobs, (1001..=1032).collect::<Vec<_>>());
        assert_eq!(first.last, 100032);
        assert!(!first.complete);
        let second = jobs_page(&c, first.last, Some(first.through)).unwrap();
        assert_eq!(second.quarantined_jobs, vec![1033, 1034, 1035]);
        assert_eq!(second.jobs, (1036..=1064).collect::<Vec<_>>());
        assert_eq!(second.last, 100064);
        assert!(!second.complete);
        let third = jobs_page(&c, second.last, Some(second.through)).unwrap();
        assert!(third.quarantined_jobs.is_empty());
        assert_eq!(third.jobs, (1065..=1075).collect::<Vec<_>>());
        assert!(third.complete);
        c.execute("DELETE FROM allocation_intents WHERE phase!=2", [])
            .unwrap();
        let mut q = c.prepare(JOBS_PAGE_SQL).unwrap();
        assert!(
            !q.query(params![0, 100075])
                .unwrap()
                .next()
                .unwrap()
                .is_some()
        );
        assert!(q.get_status(StatementStatus::VmStep) < 200);
        drop(q);
        c.execute_batch("DROP TABLE job_quarantines").unwrap();
        let empty = jobs_page(&c, 0, Some(100075)).unwrap();
        assert!(empty.complete && empty.jobs.is_empty() && empty.quarantined_jobs.is_empty());
    }
}
