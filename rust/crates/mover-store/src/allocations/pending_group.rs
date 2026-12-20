//! Pending chains are one indivisible inspection/fence unit, never fake O1 rows.
use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PendingAllocation {
    Object(Box<AllocationRecord>),
    Chain(chain::PreparedChain),
}
impl PendingAllocation {
    pub fn first_id(&self) -> i64 {
        match self {
            Self::Object(record) => record.id,
            Self::Chain(chain) => chain.plans.first().map_or(0, chain::ChainPlan::id),
        }
    }
    pub fn last_id(&self) -> i64 {
        match self {
            Self::Object(record) => record.id,
            Self::Chain(chain) => chain.plans.last().map_or(0, chain::ChainPlan::id),
        }
    }
    pub fn job_id(&self) -> i64 {
        match self {
            Self::Object(record) => record.observation.job_id,
            Self::Chain(chain) => chain.plans.first().map_or(0, |p| p.job),
        }
    }
    pub fn member_count(&self) -> usize {
        match self {
            Self::Object(_) => 1,
            Self::Chain(chain) => chain.plans.len(),
        }
    }
}
pub(crate) fn read(c: &Connection, id: i64) -> Result<PendingAllocation> {
    let raw: String = c.query_row(
        "SELECT observation FROM allocation_intents WHERE allocation_id=?1",
        [id],
        |r| r.get(0),
    )?;
    if raw.starts_with("P1;") {
        let chain = chain::read_validated(c, id)?;
        if chain.plans[0].id() != id {
            return Err(StoreError::InvalidContext);
        }
        Ok(PendingAllocation::Chain(chain))
    } else {
        Ok(PendingAllocation::Object(Box::new(pending::read_record(
            c, id,
        )?)))
    }
}
fn page(
    c: &Connection,
    job: Option<i64>,
    after: i64,
    limit: u32,
) -> Result<Vec<PendingAllocation>> {
    if after < 0 || limit == 0 || limit > PENDING_PAGE_LIMIT {
        return Err(StoreError::InvalidContext);
    }
    // A public cursor is the LAST member ID, never an internal slot. Refuse a
    // cursor in the middle rather than silently omitting half a chain.
    let previous: Option<String> = c
        .query_row(
            "SELECT observation FROM allocation_intents WHERE allocation_id=?1",
            [after],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(raw) = previous.filter(|s| s.starts_with("P1;")) {
        let plan = chain::ChainPlan::decode(&raw)?;
        if after != plan.batch + plan.count as i64 - 1 {
            return Err(StoreError::InvalidContext);
        }
    }
    let mut cursor = after;
    let mut out = Vec::new();
    while out.len() < limit as usize {
        let remaining = limit as usize - out.len();
        let ids = if let Some(job) = job {
            let mut q = c.prepare(
                "SELECT allocation_id FROM allocation_intents WHERE job_id=?1 \
                 AND phase IN (0,1,3) AND allocation_id>?2 ORDER BY allocation_id LIMIT ?3",
            )?;
            q.query_map(params![job, cursor, remaining as i64], |r| {
                r.get::<_, i64>(0)
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?
        } else {
            let mut q = c.prepare(pending::PAGE_SQL)?;
            q.query_map(params![cursor, remaining as i64], |r| r.get::<_, i64>(0))?
                .collect::<std::result::Result<Vec<_>, _>>()?
        };
        if ids.is_empty() {
            break;
        }
        for id in ids {
            if id <= cursor {
                continue;
            }
            let unit = read(c, id)?;
            if job.is_some_and(|j| unit.job_id() != j) {
                return corrupt();
            }
            cursor = unit.last_id();
            out.push(unit);
        }
    }
    Ok(out)
}
impl Store {
    /// Limit counts groups, not physical rows. At most 64 groups / 1024 members;
    /// a P1 group never straddles pages. No payload lookup or effect permission.
    pub fn pending_allocations(&self, after: i64, limit: u32) -> Result<Vec<PendingAllocation>> {
        self.call(move |db| page(&db.connection, None, after, limit))
    }
    pub fn pending_allocations_for_job(
        &self,
        job: i64,
        after: i64,
        limit: u32,
    ) -> Result<Vec<PendingAllocation>> {
        self.call(move |db| page(&db.connection, Some(job), after, limit))
    }
    pub fn mark_pending_allocation_fence(
        &self,
        expected: &PendingAllocation,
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
            if read(&tx, expected.first_id())? != expected {
                return corrupt();
            }
            let kind = match &expected {
                PendingAllocation::Object(record) if record.phase == AllocationPhase::Attached => {
                    return Err(StoreError::InvalidContext);
                }
                PendingAllocation::Object(record) => record.observation.kind,
                PendingAllocation::Chain(_) => AllocationKind::Directory,
            };
            pending::mark_fence_in(
                &tx,
                expected.job_id(),
                kind,
                expected.first_id(),
                reason,
                now,
                None,
            )?;
            tx.commit()?;
            Ok(())
        })
    }
}
impl StateInspection {
    /// Diagnostic timing only, never evidence of an effect or authority to retry.
    /// None means unknown (predecessor intent) or no longer pending/retained.
    pub fn allocation_problem_started_at(&self, id: i64) -> Result<Option<i64>> {
        if self.summary.schema_version != SCHEMA_VERSION {
            return Err(StoreError::UnsupportedSchema);
        }
        if id <= 0 {
            return Err(StoreError::InvalidContext);
        }
        Ok(self
            .connection
            .query_row(
                "SELECT started_at FROM allocation_problem_starts WHERE allocation_id=?1",
                [id],
                |row| row.get(0),
            )
            .optional()?)
    }
    pub fn pending_allocations(&self, after: i64, limit: u32) -> Result<Vec<PendingAllocation>> {
        if self.summary.schema_version != SCHEMA_VERSION {
            return Err(StoreError::UnsupportedSchema);
        }
        page(&self.connection, None, after, limit)
    }
}
