//! Timer-driven missing-file retries (docs/MISSING-FILE-RETRY-DESIGN.md): the
//! store side. Discovery of jobs to visit, fresh admission before a new claim
//! is authorized, and clock-anomaly lookups. No new state: the `missing` and
//! `claims` tables already record first absence, deadlines, blocks and
//! intents. Startup reconciliation handles unresolved allocation journals;
//! a still-fenced job cannot dispatch timer filesystem effects.
use super::*;

/// Persist an expired deadline as a block and report whether the job may
/// authorize a **new** claim now: not blocked, no cancellation requested.
pub(super) fn admissible(tx: &Connection, job_id: i64, now: i64) -> Result<bool> {
    custody::require_normal_effects(tx, job_id)?;
    tx.execute(
        "UPDATE missing SET blocked=1 WHERE job_id=?1 AND deadline<=?2",
        params![job_id, now],
    )?;
    let blocked: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM missing WHERE job_id=?1 AND blocked=1)",
        [job_id],
        |r| r.get(0),
    )?;
    Ok(!blocked && !cancellations::requested(tx, job_id)?)
}

// Bound visited headers, not returned candidates: LIMIT after a filter can
// still scan an arbitrarily large settled history in one owner command.
pub(super) const DISCOVERY_PAGE_JOBS: i64 = 32;

// Schema 20 preserves reservation facts under (job_id, file_index). Probe the
// canonical first file through that key, retaining root/path equality checks.
// Startup proves the ledger is all-files-or-empty. Quarantine skips candidates
// by marker, never by deleting these reservation facts.
pub(super) const DISCOVERY_CANDIDATE: &str = "SELECT EXISTS(SELECT 1 FROM jobs j \
     JOIN files f ON f.job_id=j.job_id AND f.file_index=0 \
     JOIN reservations r ON r.source_root_id=j.source_root_id \
      AND r.source_relative_path=CASE WHEN j.source_relative_directory='' \
          THEN f.relative_path ELSE j.source_relative_directory||'/'||f.relative_path END \
      AND r.job_id=j.job_id AND r.file_index=f.file_index \
     WHERE j.job_id=?1 AND NOT EXISTS(SELECT 1 FROM job_quarantines q \
       WHERE q.job_id=j.job_id)) AND \
     (EXISTS(SELECT 1 FROM missing WHERE job_id=?1) OR \
      EXISTS(SELECT 1 FROM claims WHERE job_id=?1) OR \
      EXISTS(SELECT 1 FROM allocation_intents WHERE job_id=?1 AND phase!=2))";

#[cfg(test)]
pub(super) type PagePause = (mpsc::SyncSender<()>, mpsc::Receiver<()>);

#[cfg(test)]
thread_local! {
    // Owner-local rendezvous: only tests install it, only the next page uses it.
    pub(super) static PAGE_PAUSE: std::cell::RefCell<Option<PagePause>> = const { std::cell::RefCell::new(None) };
}

struct DiscoveryPage {
    through: i64,
    last: i64,
    complete: bool,
    jobs: Vec<(i64, u32)>,
}

fn discovery_page(db: &Database, after: i64, through: Option<i64>) -> Result<DiscoveryPage> {
    #[cfg(test)]
    PAGE_PAUSE.with(|pause| {
        if let Some((reached, resume)) = pause.borrow_mut().take() {
            reached.send(()).unwrap();
            resume
                .recv_timeout(std::time::Duration::from_secs(30))
                .unwrap();
        }
    });
    // Capture the round fence INSIDE the first page command. A separate owner
    // call here adds another queue wait behind unrelated durable writes.
    let through = match through {
        Some(through) => through,
        None => db
            .connection
            .query_row(
                "SELECT seq FROM sqlite_sequence WHERE name='jobs'",
                [],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(0),
    };
    let ids = {
        let mut statement = db.connection.prepare(
            "SELECT job_id FROM jobs WHERE job_id>?1 AND job_id<=?2 ORDER BY job_id LIMIT ?3",
        )?;
        let rows = statement.query_map(params![after, through, DISCOVERY_PAGE_JOBS], |row| {
            row.get::<_, i64>(0)
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()?
    };
    let last = ids.last().copied().unwrap_or(after);
    // A short page or reaching the fence proves completion without queueing
    // an empty owner command (a third queue wait for a small discovery round).
    let complete = ids.len() < DISCOVERY_PAGE_JOBS as usize || last >= through;
    let mut out = Vec::new();
    for id in ids {
        // Full startup validation proves reservations are empty iff every file
        // has a confirmed claim. finish_claim removes the entire ledger in the
        // same transaction as the last receipt. Pending/settled cancellations
        // do not remove it. This avoids scanning millions of completed claims.
        let candidate: bool = db
            .connection
            .query_row(DISCOVERY_CANDIDATE, [id], |row| row.get(0))?;
        if candidate
            && !allocations::unresolved(&db.connection, id)?
            && let Some(job) = load(&db.connection, id)?
            && job.recording.handoff() != mover_core::Handoff::Ready202
        {
            out.push((id, missing_resets::epoch(&db.connection, id)?));
        }
    }
    Ok(DiscoveryPage {
        through,
        last,
        complete,
        jobs: out,
    })
}

impl Store {
    /// Jobs a retry pass may visit, ascending, with their missing-review epoch
    /// (a reviewed reset makes a job due again): handoff not complete, and a
    /// recorded first absence, an unfinished claim intent, or a partial claim
    /// (a first absence's row is removed once that file is claimed, while
    /// later files may still wait). Further gates (settled cancellation,
    /// blocks, recovery vs new claims) are the caller's.
    pub fn missing_retry_jobs(&self) -> Result<Vec<(i64, u32)>> {
        self.discover_missing_jobs(|_| {})
    }

    fn discover_missing_jobs(&self, mut page_finished: impl FnMut(i64)) -> Result<Vec<(i64, u32)>> {
        // Finite round even if producers continuously append jobs. New jobs are
        // considered next round; IDs never return after a clear. A page result
        // is only a hint: visit() still rechecks current writer state/custody.
        let mut through = None;
        let mut after = 0;
        let mut out = Vec::new();
        loop {
            let page = self.call(move |db| discovery_page(db, after, through))?;
            out.extend(page.jobs);
            if page.last != after {
                after = page.last;
                // The owner is released before this callback and the next page.
                page_finished(after);
            }
            if page.complete {
                return Ok(out);
            }
            through = Some(page.through);
        }
    }

    #[cfg(test)]
    pub(super) fn missing_retry_jobs_with_page_hook(
        &self,
        page_finished: impl FnMut(i64),
    ) -> Result<Vec<(i64, u32)>> {
        self.discover_missing_jobs(page_finished)
    }

    /// Fresh admission for a new claim (before allocation): persists an
    /// expired deadline as a block; false when blocked or a cancellation was
    /// requested. `clock` is read inside the transaction.
    pub fn claim_admissible(
        &self,
        job_id: i64,
        clock: impl FnOnce() -> i64 + Send + 'static,
    ) -> Result<bool> {
        self.call(move |db| {
            let tx = db
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            custody::require_normal_effects(&tx, job_id)?;
            // Sampled inside the transaction, immediately before the check.
            let now = clock();
            if now < 0 {
                return Err(StoreError::InvalidContext);
            }
            let ok = admissible(&tx, job_id, now)?;
            tx.commit()?;
            Ok(ok)
        })
    }

    /// `begin_claim` with fresh admission in the same transaction: Ok(false)
    /// (nothing recorded, an expired deadline persisted as a block) when the
    /// job is blocked or a cancellation was requested. `clock` is read when
    /// the transaction runs, never earlier (an Allocate may cross a deadline).
    pub fn begin_claim_admitted(
        &self,
        intent: &ClaimIntent,
        clock: impl FnOnce() -> i64 + Send + 'static,
    ) -> Result<bool> {
        let intent = intent.clone();
        self.call(move |db| db.begin_claim_inner(&intent, Some(Box::new(clock))))
    }

    /// Jobs whose missing-file deadline lies in `(after, until]` (clock-jump
    /// diagnostics: windows a forward jump may have ended early).
    pub fn missing_deadlines_between(&self, after: i64, until: i64) -> Result<Vec<i64>> {
        self.call(move |db| {
            let mut s = db.connection.prepare(
                "SELECT DISTINCT m.job_id FROM missing m WHERE deadline>?1 AND deadline<=?2 \
                 AND NOT EXISTS(SELECT 1 FROM job_quarantines q WHERE q.job_id=m.job_id) \
                 ORDER BY 1",
            )?;
            Ok(s.query_map(params![after, until], |r| r.get::<_, i64>(0))?
                .collect::<std::result::Result<Vec<_>, _>>()?)
        })
    }

    /// Jobs whose current window started after `now` (wall clock set back
    /// below a window's start). A window's start is the reviewed reset's own
    /// recorded time when that reset set the current deadline, else the first
    /// absence (`deadline - the job's window`).
    pub fn missing_recorded_after(&self, now: i64) -> Result<Vec<i64>> {
        self.call(move |db| {
            let mut s = db.connection.prepare(
                "SELECT DISTINCT m.job_id FROM missing m JOIN jobs j ON j.job_id=m.job_id \
                 WHERE NOT EXISTS(SELECT 1 FROM job_quarantines q WHERE q.job_id=m.job_id) \
                 AND COALESCE((SELECT max(r.recorded_at) FROM missing_resets r \
                 WHERE r.job_id=m.job_id \
                 AND r.file_index=m.file_index AND r.new_deadline=m.deadline), \
                 m.deadline - j.missing_retry_seconds) > ?1 ORDER BY 1",
            )?;
            Ok(s.query_map([now], |r| r.get::<_, i64>(0))?
                .collect::<std::result::Result<Vec<_>, _>>()?)
        })
    }
}
