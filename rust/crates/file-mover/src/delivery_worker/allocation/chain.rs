//! One durable chain permission, buffered positive outcomes, one atomic attach.
use super::*;
pub(crate) struct ChildChain {
    prepared: PreparedChain,
    completed: Vec<AllocationRecord>,
}
impl ChildChain {
    pub(super) fn prepare(&self, obs: &AllocationObservation) -> Result<AllocationRecord> {
        let slot = self.completed.len();
        if !self
            .prepared
            .observation_matches(slot, obs, &self.completed)?
        {
            return Err("chain observation scope mismatch".into());
        }
        Ok(AllocationRecord {
            id: self.prepared.plans[slot].id(),
            authorization: self.prepared.authorization.clone(),
            observation: obs.clone(),
            phase: AllocationPhase::Prepared,
            receipt: None,
        })
    }
}
fn proposals(t: &Transfer, first: &AllocationObservation) -> Result<Option<Vec<ChainPlan>>> {
    let known = ChainParent::Known(first.parent.clone(), first.directory_modes[1]);
    let mut entries = Vec::new();
    match first.kind {
        AllocationKind::Payload | AllocationKind::Manifest => {
            entries.push((first.kind, first.relative_path.clone(), known));
        }
        AllocationKind::Directory
            if t.file_index == 0 && first.relative_path == t.recording_directory =>
        {
            entries.push((
                AllocationKind::Directory,
                t.recording_directory.clone(),
                known,
            ));
            entries.push((
                AllocationKind::Directory,
                format!("{}/.staging", t.recording_directory),
                ChainParent::Prior(0),
            ));
            let mut path = t.recording_directory.clone();
            let mut parent = 0;
            let parts = t.relative_name.split('/').collect::<Vec<_>>();
            for part in &parts[..parts.len() - 1] {
                path.push('/');
                path.push_str(part);
                entries.push((
                    AllocationKind::Directory,
                    path.clone(),
                    ChainParent::Prior(parent),
                ));
                parent = entries.len() - 1;
            }
            entries.push((
                AllocationKind::Payload,
                format!("{}/.staging/1.part", t.recording_directory),
                ChainParent::Prior(1),
            ));
        }
        AllocationKind::Directory
            if t.file_index > 0
                && !t.relative_name.contains('/')
                && first.relative_path
                    == format!("{}/.staging/{}", t.recording_directory, t.file_index) =>
        {
            entries.push((
                AllocationKind::Directory,
                first.relative_path.clone(),
                known,
            ));
            entries.push((
                AllocationKind::Payload,
                format!("{}/1.part", first.relative_path),
                ChainParent::Prior(0),
            ));
        }
        _ => return Ok(None),
    }
    if entries.len() > CHAIN_LIMIT {
        return Ok(None);
    }
    let count = entries.len();
    let mut result = Vec::new();
    for (slot, (kind, path, parent)) in entries.into_iter().enumerate() {
        result.push(ChainPlan {
            batch: 0,
            slot,
            count,
            job: t.job_id,
            file: t.file_index,
            kind,
            attempt: if kind == AllocationKind::Directory {
                0
            } else if first.kind == AllocationKind::Directory {
                1
            } else {
                first.attempt
            },
            root_path: first.root_path.clone(),
            relative_path: path,
            root: first.root.clone(),
            namespace: first.namespace.clone(),
            root_mode: first.directory_modes[0],
            namespace_mode: first.directory_modes[2],
            parent,
        });
    }
    Ok(Some(result))
}
impl Scope {
    fn allows_plan(&self, p: &ChainPlan) -> bool {
        let t = &self.template;
        if p.job != t.job_id || p.file != t.file_index || p.root_path != t.destination_root {
            return false;
        }
        let staging = if t.file_index == 0 {
            format!("{}/.staging", t.recording_directory)
        } else {
            format!("{}/.staging/{}", t.recording_directory, t.file_index)
        };
        match p.kind {
            AllocationKind::Claim => false,
            AllocationKind::Manifest => {
                self.manifest
                    && p.attempt == t.attempt
                    && p.relative_path
                        == format!("{}/.staging/COMMITTED.part", t.recording_directory)
            }
            AllocationKind::Payload => {
                !self.manifest
                    && p.attempt == t.attempt
                    && p.relative_path == format!("{staging}/{}.part", t.attempt)
            }
            AllocationKind::Directory => {
                !self.manifest
                    && p.attempt == 0
                    && (p.relative_path == t.recording_directory
                        || p.relative_path == staging
                        || p.relative_path == format!("{}/.staging", t.recording_directory)
                        || format!("{}/{}", t.recording_directory, t.relative_name)
                            .starts_with(&(p.relative_path.clone() + "/")))
            }
        }
    }
}
impl Session {
    pub(super) fn chain_prepare(
        &mut self,
        store: &Store,
        scope: &Scope,
        chain: PreparedChain,
    ) -> Result<Vec<String>> {
        if self.chain.is_some()
            || !self.allocations.is_empty()
            || chain.plans.is_empty()
            || chain.plans.len() > CHAIN_LIMIT
            || chain.plans.iter().any(|p| !scope.allows_plan(p))
        {
            return Err("chain prepare scope mismatch".into());
        }
        let _timing = span("chain_prepare_owner", self.job, -1, 0);
        let prepared = store
            .prepare_destination_chain(chain, mover_fs::allocation::checkpoint)
            .map_err(store_error)?;
        let wire = prepared
            .plans
            .iter()
            .map(ChainPlan::encode)
            .collect::<mover_store::Result<_>>()?;
        self.chain = Some(prepared);
        Ok(wire)
    }
    pub(super) fn chain_receipt(
        &mut self,
        scope: &Scope,
        auth: &AllocationAuthorization,
        mut record: AllocationRecord,
        receipt: AllocationReceipt,
    ) -> Result<AllocationRecord> {
        let _timing = span(
            "chain_receipt_buffer",
            self.job,
            record.observation.file_index,
            record.id,
        );
        let chain = self.chain.as_ref().ok_or("unexpected chain receipt")?;
        let slot = self.allocations.len();
        if record.authorization != *auth
            || chain.authorization != *auth
            || record.phase != AllocationPhase::Prepared
            || record.receipt.is_some()
            || record.id != chain.plans.get(slot).ok_or("extra chain receipt")?.id()
            || !scope.allows(&record.observation)
            || !chain.observation_matches(slot, &record.observation, &self.allocations)?
        {
            return Err("chain receipt scope mismatch".into());
        }
        record.phase = AllocationPhase::Receipted;
        record.receipt = Some(receipt);
        self.allocations.push(record.clone());
        // Validate the full prefix as a shorter view, without treating its
        // non-durable acknowledgement as an attached effect permit.
        let mut prefix = chain.clone();
        prefix.plans.truncate(self.allocations.len());
        prefix.check_records(&self.allocations)?;
        Ok(record)
    }
    pub(super) fn chain_no_create(
        &mut self,
        store: &Store,
        auth: &AllocationAuthorization,
        batch: i64,
    ) -> Result<()> {
        let chain = self.chain.as_ref().ok_or("unknown chain NoCreate")?;
        if !self.allocations.is_empty()
            || chain.authorization != *auth
            || chain.plans.first().ok_or("empty chain")?.batch != batch
        {
            return Err("chain NoCreate is not an untouched current chain".into());
        }
        store.retire_destination_chain_no_create(chain, mover_fs::allocation::checkpoint)?;
        self.chain = None;
        Ok(())
    }
}
impl ChildSink<'_> {
    pub(super) fn begin_planned_chain(
        &mut self,
        t: &Transfer,
        first: &AllocationObservation,
    ) -> Result<()> {
        if self.chain_attempted || self.recovery {
            return Ok(());
        }
        self.chain_attempted = true;
        #[cfg(feature = "nfs-qualification")]
        if std::env::var("FILE_MOVER_QUALIFICATION_ALLOCATION_LEGACY")
            .ok()
            .as_deref()
            == Some("1")
        {
            return Ok(());
        }
        let Some(plans) = proposals(t, first)? else {
            return Ok(());
        };
        let wire = plans
            .iter()
            .map(ChainPlan::encode)
            .collect::<mover_store::Result<Vec<_>>>()?;
        // Reserve growth for assigned i64 IDs and framing; oversized plans use
        // the unchanged per-object protocol before any create or batch commit.
        if serde_json::to_vec(&wire)?.len() + 4096 > EVENT_LIMIT {
            return Ok(());
        }
        let _timing = span("chain_prepare_ipc", t.job_id, t.file_index as i64, 0);
        let ack = self.exchange_ack(Event::ChainPrepare { plans: wire })?;
        if ack.record.is_some() || ack.deferred {
            return Err("invalid chain permission".into());
        }
        let received = ack
            .chain
            .ok_or("missing chain permission")?
            .into_iter()
            .map(|p| ChainPlan::decode(&p))
            .collect::<mover_store::Result<Vec<_>>>()?;
        let batch = received.first().ok_or("empty chain permission")?.batch;
        if batch <= 0 || received.len() != plans.len() {
            return Err("invalid chain IDs".into());
        }
        for (mut expected, actual) in plans.into_iter().zip(&received) {
            expected.batch = batch;
            if expected != *actual {
                return Err("chain permission changed".into());
            }
        }
        self.chain = Some(ChildChain {
            prepared: PreparedChain {
                authorization: self.authorization.clone(),
                plans: received,
            },
            completed: Vec::new(),
        });
        mover_fs::qualification_pause("destination_chain_prepared")?;
        Ok(())
    }
    pub(super) fn planned_receipt(
        &mut self,
        record: &AllocationRecord,
        receipt: &AllocationReceipt,
    ) -> Result<()> {
        let _timing = span(
            "chain_receipt_ipc",
            record.observation.job_id,
            record.observation.file_index,
            record.id,
        );
        let ack = self.exchange_ack(Event::ChainReceipt {
            record: Wire::new(record)?,
            receipt: receipt.encode()?,
        })?;
        if !ack.deferred || ack.chain.is_some() {
            return Err("chain receipt ack must be deferred".into());
        }
        let mut expected = record.clone();
        expected.phase = AllocationPhase::Receipted;
        expected.receipt = Some(receipt.clone());
        if ack.record.ok_or("missing buffered receipt ack")?.decode()? != expected {
            return Err("buffered chain receipt mismatch".into());
        }
        self.chain
            .as_mut()
            .ok_or("chain missing")?
            .completed
            .push(expected);
        Ok(())
    }
    pub(super) fn planned_no_create(&mut self, record: &AllocationRecord) -> Result<()> {
        let chain = self.chain.as_ref().ok_or("chain missing")?;
        if chain.prepare(&record.observation)? != *record {
            return Err("chain NoCreate scope mismatch".into());
        }
        if !chain.completed.is_empty() {
            // This member definitely was not created, but earlier synced
            // members may exist. Keep the entire Prepared group fenced. No
            // retirement command is sent, and the caller retains its original
            // native error/errno instead of replacing it with a generic fence.
            return Ok(());
        }
        let batch = chain.prepared.plans[0].batch;
        let ack = self.exchange_ack(Event::ChainNoCreate { batch })?;
        if ack.deferred || ack.chain.is_some() || ack.record.is_some() {
            return Err("invalid chain NoCreate acknowledgement".into());
        }
        self.chain = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn later_chain_no_create_preserves_the_group_without_masking_the_native_error() {
        let mut first = super::super::tests::record();
        first.observation.kind = AllocationKind::Directory;
        first.observation.file_index = -1;
        first.observation.attempt = 0;
        first.observation.relative_path = "1/.staging".into();
        let mut object = first.observation.parent.clone();
        object.inode = 20;
        first.phase = AllocationPhase::Receipted;
        first.receipt = Some(AllocationReceipt {
            allocation_id: first.id,
            descriptor_sha256: mover_store::allocations::allocation_digest(
                &first.authorization,
                &first.observation,
            )
            .unwrap(),
            object: object.clone(),
            mode: 0o700,
            synced: true,
        });
        let directory = ChainPlan {
            batch: first.id,
            slot: 0,
            count: 2,
            job: 1,
            file: 0,
            kind: AllocationKind::Directory,
            attempt: 0,
            root_path: first.observation.root_path.clone(),
            relative_path: first.observation.relative_path.clone(),
            root: first.observation.root.clone(),
            namespace: first.observation.namespace.clone(),
            root_mode: first.observation.directory_modes[0],
            namespace_mode: first.observation.directory_modes[2],
            parent: ChainParent::Known(first.observation.parent.clone(), 0o700),
        };
        let mut payload = directory.clone();
        payload.slot = 1;
        payload.kind = AllocationKind::Payload;
        payload.attempt = 1;
        payload.relative_path = "1/.staging/1.part".into();
        payload.parent = ChainParent::Prior(0);
        let chain = ChildChain {
            prepared: PreparedChain {
                authorization: first.authorization.clone(),
                plans: vec![directory, payload],
            },
            completed: vec![first.clone()],
        };
        let mut observed = super::super::tests::record().observation;
        observed.parent = object;
        let untouched_member = chain.prepare(&observed).unwrap();
        let (mut child, mut peer) = UnixStream::pair().unwrap();
        peer.set_nonblocking(true).unwrap();
        let mut sink = ChildSink {
            channel: &mut child,
            sequence: 1,
            recovery: false,
            authorization: first.authorization,
            known_directories: Vec::new(),
            chain: Some(chain),
            chain_attempted: true,
        };
        let mut wrong = untouched_member.clone();
        wrong.id += 1;
        assert!(sink.planned_no_create(&wrong).is_err());
        sink.planned_no_create(&untouched_member).unwrap();
        let retained = sink.chain.as_ref().unwrap();
        assert_eq!(retained.completed.len(), 1);
        assert_eq!(retained.prepared.plans.len(), 2);
        // No retirement request and no waiter for a writer ack. The filesystem
        // caller can now return its original staging_allocate/errno diagnostic.
        let mut byte = [0];
        assert_eq!(
            peer.read(&mut byte).expect_err("no retirement IPC").kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
}
