//! Bounded rendezvous on the inherited delivery channel. No child SQLite access.
use super::*;
pub(super) mod chain;
use mover_fs::delivery_timing::span;
use mover_store::allocations::chain::{CHAIN_LIMIT, ChainParent, ChainPlan, PreparedChain};
use mover_store::allocations::{
    AllocationAuthorization, AllocationKind, AllocationObservation, AllocationPhase,
    AllocationReceipt, AllocationRecord,
};
pub(super) const EVENT_LIMIT: usize = 65536;
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Wire {
    id: i64,
    authorization: String,
    observation: String,
    phase: i64,
    receipt: Option<String>,
}
impl Wire {
    fn new(r: &AllocationRecord) -> Result<Self> {
        Ok(Self {
            id: r.id,
            authorization: r.authorization.encode()?,
            observation: r.observation.encode()?,
            phase: r.phase as i64,
            receipt: r
                .receipt
                .as_ref()
                .map(AllocationReceipt::encode)
                .transpose()?,
        })
    }
    fn decode(self) -> Result<AllocationRecord> {
        Ok(AllocationRecord {
            id: self.id,
            authorization: AllocationAuthorization::decode(&self.authorization)?,
            observation: AllocationObservation::decode(&self.observation)?,
            phase: match self.phase {
                0 => AllocationPhase::Prepared,
                1 => AllocationPhase::Receipted,
                _ => return Err("invalid allocation phase".into()),
            },
            receipt: self
                .receipt
                .as_deref()
                .map(AllocationReceipt::decode)
                .transpose()?,
        })
    }
}
#[derive(Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
enum Event {
    Prepare { observation: String },
    Receipt { record: Wire, receipt: String },
    NoCreate { record: Wire },
    Existing { observation: String, object: String },
    ChainPrepare { plans: Vec<String> },
    ChainReceipt { record: Wire, receipt: String },
    ChainNoCreate { batch: i64 },
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Envelope {
    allocation_event: Event,
    version: u32,
    sequence: u64,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ack {
    version: u32,
    sequence: u64,
    record: Option<Wire>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    chain: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "no_leftovers")]
    deferred: bool,
}
pub(super) struct Scope {
    template: Transfer,
    manifest: bool,
}
impl Scope {
    pub(super) fn command(command: &Operation) -> Result<Self> {
        let (assignment, restart, manifest) = match command {
            Operation::Prepare { assignment } => (assignment, false, false),
            Operation::Restart { assignment } => (assignment, true, false),
            Operation::Manifest {
                assignment,
                manifest,
            } if manifest.phase == 0 => (assignment, false, true),
            _ => return Err("allocation exchange outside create command".into()),
        };
        let (mut template, _, embedded) = assignment.clone().decode()?;
        if embedded.is_some() {
            return Err("unexpected embedded manifest".into());
        }
        if restart {
            template.attempt += 1;
        }
        Ok(Self { template, manifest })
    }
    pub(super) fn complete(&self, records: &[AllocationRecord]) -> Result<()> {
        let required = if self.manifest {
            AllocationKind::Manifest
        } else {
            AllocationKind::Payload
        };
        if !records.iter().any(|r| r.observation.kind == required)
            || records.iter().any(|r| {
                r.phase != AllocationPhase::Receipted
                    || r.receipt.is_none()
                    || !self.allows(&r.observation)
            })
        {
            return Err("create receipt lacks committed allocation receipts".into());
        }
        Ok(())
    }
    fn allows(&self, o: &AllocationObservation) -> bool {
        let t = &self.template;
        if o.job_id != t.job_id || o.root_path != t.destination_root {
            return false;
        }
        let staging = if t.file_index == 0 {
            format!("{}/.staging", t.recording_directory)
        } else {
            format!("{}/.staging/{}", t.recording_directory, t.file_index)
        };
        match o.kind {
            AllocationKind::Claim => false,
            AllocationKind::Manifest => {
                self.manifest
                    && o.attempt == t.attempt
                    && o.relative_path
                        == format!("{}/.staging/COMMITTED.part", t.recording_directory)
            }
            AllocationKind::Payload => {
                !self.manifest
                    && o.file_index == t.file_index as i64
                    && o.attempt == t.attempt
                    && o.relative_path == format!("{staging}/{}.part", t.attempt)
            }
            AllocationKind::Directory => {
                !self.manifest
                    && (o.relative_path == t.recording_directory
                        || o.relative_path == staging
                        || o.relative_path == format!("{}/.staging", t.recording_directory)
                        || format!("{}/{}", t.recording_directory, t.relative_name)
                            .starts_with(&(o.relative_path.clone() + "/")))
            }
        }
    }
}
impl Session {
    pub(super) fn allocation_auth(&self) -> Result<AllocationAuthorization> {
        let source = self
            .source_authorization
            .as_ref()
            .ok_or("source authorization required")?;
        let receipt: mover_fs::EnrollmentReceipt = serde_json::from_str(
            &source
                .enrollment
                .as_ref()
                .ok_or("enrollment required")?
                .receipt,
        )?;
        receipt.validate(source)?;
        let dest = self
            .destination_authorization
            .as_ref()
            .ok_or("destination authorization required")?;
        Ok(AllocationAuthorization {
            instance_id: receipt.state_instance_id,
            worker_epoch: self.worker_epoch.clone(),
            binding: dest.binding.encode(),
            scope_pin: dest.observation.clone(),
        })
    }
    pub(super) fn allocation_event(
        &mut self,
        store: &Store,
        scope: &Scope,
        envelope: Envelope,
    ) -> Result<()> {
        if envelope.version != 2 || envelope.sequence != self.sequence {
            return Err("allocation event sequence mismatch".into());
        }
        let auth = self.allocation_auth()?;
        let mut prepared_chain = None;
        let mut deferred = false;
        let record = match envelope.allocation_event {
            Event::ChainPrepare { plans } => {
                let plans = plans
                    .into_iter()
                    .map(|p| ChainPlan::decode(&p))
                    .collect::<mover_store::Result<Vec<_>>>()?;
                prepared_chain = Some(self.chain_prepare(
                    store,
                    scope,
                    PreparedChain {
                        authorization: auth,
                        plans,
                    },
                )?);
                None
            }
            Event::ChainReceipt { record, receipt } => {
                deferred = true;
                Some(self.chain_receipt(
                    scope,
                    &auth,
                    record.decode()?,
                    AllocationReceipt::decode(&receipt)?,
                )?)
            }
            Event::ChainNoCreate { batch } => {
                self.chain_no_create(store, &auth, batch)?;
                None
            }
            Event::Prepare { observation } => {
                let obs = AllocationObservation::decode(&observation)?;
                if !scope.allows(&obs) {
                    return Err("allocation scope mismatch".into());
                }
                let _timing = span("allocation_prepare_owner", obs.job_id, obs.file_index, 0);
                let record = if self.recovery {
                    store.resume_destination_allocation(auth, obs, mover_fs::allocation::checkpoint)
                } else {
                    store.prepare_destination_allocation(
                        auth,
                        obs,
                        mover_fs::allocation::checkpoint,
                    )
                }
                .map_err(store_error)?;
                self.allocations.push(record.clone());
                Some(record)
            }
            Event::Receipt { record, receipt } => {
                let record = record.decode()?;
                let receipt = AllocationReceipt::decode(&receipt)?;
                let slot = self
                    .allocations
                    .iter()
                    .position(|r| *r == record)
                    .ok_or("allocation receipt has no current preparation")?;
                let authorized = record.authorization == auth
                    || self.recovery
                        && record.authorization.instance_id == auth.instance_id
                        && record.authorization.binding == auth.binding
                        && record.authorization.scope_pin == auth.scope_pin;
                if !authorized || !scope.allows(&record.observation) {
                    return Err("allocation receipt scope mismatch".into());
                }
                let _timing = span(
                    "allocation_receipt_owner",
                    record.observation.job_id,
                    record.observation.file_index,
                    record.id,
                );
                let record = store.receipt_destination_allocation(
                    &record,
                    receipt,
                    mover_fs::allocation::checkpoint,
                )?;
                self.allocations[slot] = record.clone();
                Some(record)
            }
            Event::NoCreate { record } => {
                let record = record.decode()?;
                let slot = self
                    .allocations
                    .iter()
                    .position(|r| *r == record)
                    .ok_or("allocation NoCreate has no current preparation")?;
                if record.authorization != auth
                    || !scope.allows(&record.observation)
                    || record.phase != AllocationPhase::Prepared
                    || record.receipt.is_some()
                {
                    return Err("allocation NoCreate scope mismatch".into());
                }
                store.retire_destination_allocation_no_create(
                    &record,
                    mover_fs::allocation::checkpoint,
                )?;
                self.allocations.remove(slot);
                None
            }
            Event::Existing {
                observation,
                object,
            } => {
                let obs = AllocationObservation::decode(&observation)?;
                if obs.kind != AllocationKind::Directory || !scope.allows(&obs) {
                    return Err("shared directory scope mismatch".into());
                }
                let object = ObjectIdentity::decode(&object).ok_or("invalid directory identity")?;
                if let Some(record) =
                    store.validate_destination_directory(obs.job_id, &obs.relative_path, &object)?
                    && record.phase == AllocationPhase::Receipted
                    && !self.allocations.iter().any(|r| r.id == record.id)
                {
                    self.allocations.push(record);
                }
                None
            }
        };
        write_frame(
            &mut self.channel,
            &serde_json::to_vec(&Ack {
                version: 2,
                sequence: self.sequence,
                record: record.as_ref().map(Wire::new).transpose()?,
                chain: prepared_chain,
                deferred,
            })?,
            EVENT_LIMIT,
        )
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct KnownDirectory {
    job_id: i64,
    relative_path: String,
    object: String,
    mode: u32,
}
impl From<mover_store::KnownAllocationDirectory> for KnownDirectory {
    fn from(proof: mover_store::KnownAllocationDirectory) -> Self {
        Self {
            job_id: proof.job_id,
            relative_path: proof.relative_path,
            object: proof.object.encode(),
            mode: proof.mode,
        }
    }
}
pub(super) struct ChildSink<'a> {
    pub(super) channel: &'a mut UnixStream,
    pub(super) sequence: u64,
    pub(super) recovery: bool,
    pub(super) authorization: AllocationAuthorization,
    pub(super) known_directories: Vec<KnownDirectory>,
    pub(super) chain: Option<chain::ChildChain>,
    pub(super) chain_attempted: bool,
}
impl ChildSink<'_> {
    fn exchange_ack(&mut self, event: Event) -> Result<Ack> {
        write_frame(
            self.channel,
            &serde_json::to_vec(&Envelope {
                version: 2,
                sequence: self.sequence,
                allocation_event: event,
            })?,
            EVENT_LIMIT,
        )?;
        let bytes = child_frame(self.channel)?.ok_or("allocation acknowledgement missing")?;
        if bytes.len() > EVENT_LIMIT {
            return Err("allocation acknowledgement too large".into());
        }
        let ack: Ack = serde_json::from_slice(&bytes)?;
        if ack.version != 2 || ack.sequence != self.sequence {
            return Err("allocation acknowledgement sequence mismatch".into());
        }
        Ok(ack)
    }
    fn exchange(&mut self, event: Event) -> Result<Option<AllocationRecord>> {
        let ack = self.exchange_ack(event)?;
        if ack.deferred || ack.chain.is_some() {
            return Err("unexpected deferred acknowledgement".into());
        }
        ack.record.map(Wire::decode).transpose()
    }
}
impl mover_fs::allocation::AllocationSink for ChildSink<'_> {
    fn begin_chain(&mut self, t: &Transfer, first: &AllocationObservation) -> Result<()> {
        self.begin_planned_chain(t, first)
    }
    fn receipts_deferred(&self) -> bool {
        self.chain.is_some()
    }
    fn resuming(&self) -> bool {
        self.recovery
    }
    fn replaying(&self, record: &AllocationRecord) -> bool {
        self.recovery && record.authorization.worker_epoch != self.authorization.worker_epoch
    }
    fn prepare(&mut self, obs: &AllocationObservation) -> Result<AllocationRecord> {
        if let Some(chain) = &self.chain {
            return chain.prepare(obs);
        }
        let _timing = span("allocation_prepare_ipc", obs.job_id, obs.file_index, 0);
        let record = self
            .exchange(Event::Prepare {
                observation: obs.encode()?,
            })?
            .ok_or("missing prepared allocation")?;
        let authorized = record.authorization == self.authorization
            || self.recovery
                && record.authorization.instance_id == self.authorization.instance_id
                && record.authorization.binding == self.authorization.binding
                && record.authorization.scope_pin == self.authorization.scope_pin;
        let observation = if self.recovery {
            mover_store::allocations::same_allocation_scope(&record.observation, obs)
        } else {
            record.observation == *obs
        };
        let phase = record.phase == AllocationPhase::Prepared && record.receipt.is_none()
            || self.recovery
                && record.phase == AllocationPhase::Receipted
                && record.receipt.is_some();
        if !authorized || !observation || !phase || record.id <= 0 {
            return Err("allocation acknowledgement authority mismatch".into());
        }
        Ok(record)
    }
    fn no_create(&mut self, record: &AllocationRecord) -> Result<()> {
        if self.chain.is_some() {
            return self.planned_no_create(record);
        }
        if self
            .exchange(Event::NoCreate {
                record: Wire::new(record)?,
            })?
            .is_some()
        {
            return Err("invalid NoCreate acknowledgement".into());
        }
        Ok(())
    }
    fn receipt(&mut self, record: &AllocationRecord, receipt: &AllocationReceipt) -> Result<()> {
        if self.chain.is_some() {
            return self.planned_receipt(record, receipt);
        }
        let _timing = span(
            "allocation_receipt_ipc",
            record.observation.job_id,
            record.observation.file_index,
            record.id,
        );
        let ack = self
            .exchange(Event::Receipt {
                record: Wire::new(record)?,
                receipt: receipt.encode()?,
            })?
            .ok_or("missing allocation receipt acknowledgement")?;
        let mut expected = record.clone();
        expected.phase = AllocationPhase::Receipted;
        expected.receipt = Some(receipt.clone());
        if ack != expected {
            return Err("allocation receipt acknowledgement mismatch".into());
        }
        Ok(())
    }
    fn known_directory(
        &self,
        observation: &AllocationObservation,
        actual: &ObjectIdentity,
        mode: u32,
    ) -> Result<bool> {
        let Some(proof) = self.known_directories.iter().find(|proof| {
            proof.job_id == observation.job_id && proof.relative_path == observation.relative_path
        }) else {
            return Ok(false);
        };
        let expected =
            ObjectIdentity::decode(&proof.object).ok_or("invalid attached directory proof")?;
        if observation.kind != AllocationKind::Directory
            || proof.mode != 0o700
            || mode != proof.mode
            || (actual.device, actual.inode, actual.uid)
                != (expected.device, expected.inode, expected.uid)
        {
            return Err("attached directory identity or mode changed".into());
        }
        Ok(true)
    }
    fn existing(&mut self, obs: &AllocationObservation, object: &ObjectIdentity) -> Result<()> {
        if self
            .exchange(Event::Existing {
                observation: obs.encode()?,
                object: object.encode(),
            })?
            .is_some()
        {
            return Err("invalid shared directory acknowledgement".into());
        }
        Ok(())
    }
}

fn store_error(error: mover_store::StoreError) -> Box<dyn std::error::Error> {
    if matches!(error, mover_store::StoreError::Cancelled) {
        Box::new(DeliveryCancelled)
    } else {
        Box::new(error)
    }
}
pub(super) fn save_transfer(store: &Store, t: &Transfer, session: &mut Session) -> Result<()> {
    let records = std::mem::take(&mut session.allocations);
    let _timing = span(
        "allocation_transfer_attach",
        t.job_id,
        t.file_index as i64,
        0,
    );
    store
        .save_destination_chain_transfer(t, &records, mover_fs::allocation::checkpoint)
        .map_err(store_error)?;
    session.chain = None;
    mover_fs::allocation::attached(&records)
}
pub(super) fn save_manifest(
    store: &Store,
    m: &ManifestRecord,
    session: &mut Session,
) -> Result<()> {
    let records = std::mem::take(&mut session.allocations);
    let _timing = span("allocation_manifest_attach", m.job_id, -1, 0);
    store
        .save_destination_chain_manifest(m, &records, mover_fs::allocation::checkpoint)
        .map_err(store_error)?;
    session.chain = None;
    mover_fs::allocation::attached(&records)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_policy_cancellation_is_not_a_delivery_failure() {
        assert!(store_error(mover_store::StoreError::Cancelled).is::<DeliveryCancelled>());
        let capacity = store_error(mover_store::StoreError::AdmissionFull);
        assert!(capacity.is::<mover_store::StoreError>());
    }
    pub(super) fn record() -> AllocationRecord {
        let id = |inode| ObjectIdentity {
            birth_time: None,
            device: 1,
            inode,
            uid: 1000,
            size: 0,
            modified_seconds: 1,
            modified_nanos: 0,
            links: 1,
        };
        AllocationRecord {
            id: 1,
            authorization: AllocationAuthorization {
                instance_id: "a".repeat(32),
                worker_epoch: "epoch".into(),
                binding: "binding".into(),
                scope_pin: "pin".into(),
            },
            observation: AllocationObservation {
                kind: AllocationKind::Payload,
                job_id: 1,
                file_index: 0,
                attempt: 1,
                root_path: "/destination".into(),
                relative_path: "1/.staging/1.part".into(),
                root: id(10),
                parent: id(11),
                namespace: id(12),
                directory_modes: [0o755, 0o700, 0o700],
                source_name: None,
                source: None,
                expected_size: None,
                size_policy_enabled: false,
            },
            phase: AllocationPhase::Prepared,
            receipt: None,
        }
    }
    fn scope() -> Scope {
        let r = record();
        let o = r.observation;
        Scope {
            template: Transfer {
                job_id: 1,
                recording_directory: "1".into(),
                file_index: 0,
                attempt: 1,
                destination_root: o.root_path,
                relative_name: "nested/data".into(),
                root: o.root,
                area: o.parent.clone(),
                parent: o.parent.clone(),
                staging_directory: o.parent,
                stage: o.namespace,
                sha256: None,
                phase: TransferPhase::Intent,
            },
            manifest: false,
        }
    }
    #[test]
    fn create_cannot_complete_without_a_receipted_in_scope_payload() {
        let scope = scope();
        let mut r = record();
        assert!(scope.complete(&[]).is_err());
        assert!(scope.complete(&[r.clone()]).is_err());
        r.phase = AllocationPhase::Receipted;
        let mut object = r.observation.root.clone();
        object.inode = 20;
        r.receipt = Some(AllocationReceipt {
            allocation_id: r.id,
            descriptor_sha256: mover_store::allocations::allocation_digest(
                &r.authorization,
                &r.observation,
            )
            .unwrap(),
            object,
            mode: 0o600,
            synced: true,
        });
        scope.complete(&[r.clone()]).unwrap();
        r.observation.file_index = 1;
        assert!(scope.complete(&[r]).is_err());
    }
    #[test]
    fn normal_message_scope_rejects_cross_job_root_attempt_and_class() {
        let scope = scope();
        let good = record().observation;
        assert!(scope.allows(&good));
        for case in 0..4 {
            let mut bad = good.clone();
            match case {
                0 => bad.job_id = 2,
                1 => bad.root_path = "/other".into(),
                2 => bad.attempt = 2,
                _ => bad.kind = AllocationKind::Manifest,
            }
            assert!(!scope.allows(&bad));
        }
    }
    #[test]
    fn maximum_canonical_allocation_frames_fit_the_private_event_bound() {
        let mut r = record();
        r.authorization.worker_epoch = "e".repeat(4096);
        r.authorization.binding = "b".repeat(4096);
        r.authorization.scope_pin = "p".repeat(2048);
        r.observation.root_path = format!("/{}", "r".repeat(8191));
        let receipt = AllocationReceipt {
            allocation_id: r.id,
            descriptor_sha256: mover_store::allocations::allocation_digest(
                &r.authorization,
                &r.observation,
            )
            .unwrap(),
            object: r.observation.root.clone(),
            mode: 0o600,
            synced: true,
        };
        let event = Envelope {
            version: 2,
            sequence: 2048,
            allocation_event: Event::Receipt {
                record: Wire::new(&r).unwrap(),
                receipt: receipt.encode().unwrap(),
            },
        };
        assert!(serde_json::to_vec(&event).unwrap().len() <= EVENT_LIMIT);
        let ack = Ack {
            chain: None,
            deferred: false,
            version: 2,
            sequence: 2048,
            record: Some(Wire::new(&r).unwrap()),
        };
        assert!(serde_json::to_vec(&ack).unwrap().len() <= EVENT_LIMIT);
    }
    #[test]
    fn no_create_is_a_scoped_event_and_cannot_complete_a_payload_command() {
        let record = record();
        let event = Envelope {
            version: 2,
            sequence: 1,
            allocation_event: Event::NoCreate {
                record: Wire::new(&record).unwrap(),
            },
        };
        let bytes = serde_json::to_vec(&event).unwrap();
        assert!(bytes.len() <= EVENT_LIMIT);
        let parsed: Envelope = serde_json::from_slice(&bytes).unwrap();
        let Event::NoCreate { record: wire } = parsed.allocation_event else {
            panic!("NoCreate event changed")
        };
        assert_eq!(wire.decode().unwrap(), record);
        assert!(scope().complete(&[]).is_err());
    }
    #[test]
    fn cached_attached_directory_checks_identity_mode_and_job_without_a_socket_round_trip() {
        use mover_fs::allocation::AllocationSink;
        let r = record();
        let (mut peer, mut child) = UnixStream::pair().unwrap();
        peer.set_nonblocking(true).unwrap();
        let mut observation = r.observation;
        observation.kind = AllocationKind::Directory;
        observation.relative_path = "1/nested".into();
        observation.file_index = -1;
        observation.attempt = 0;
        let object = observation.parent.clone();
        let sink = ChildSink {
            chain: None,
            chain_attempted: false,
            channel: &mut child,
            sequence: 1,
            recovery: false,
            authorization: r.authorization,
            known_directories: vec![KnownDirectory {
                job_id: 1,
                relative_path: observation.relative_path.clone(),
                object: object.encode(),
                mode: 0o700,
            }],
        };
        assert!(sink.known_directory(&observation, &object, 0o700).unwrap());
        assert!(sink.known_directory(&observation, &object, 0o750).is_err());
        let mut changed = object.clone();
        changed.inode += 1;
        assert!(sink.known_directory(&observation, &changed, 0o700).is_err());
        observation.job_id = 2;
        assert!(!sink.known_directory(&observation, &object, 0o700).unwrap());
        let mut byte = [0];
        assert_eq!(
            peer.read(&mut byte).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
    #[test]
    fn attached_directory_cache_falls_back_at_the_prepare_assignment_bound() {
        let t = scope().template;
        let c = ClaimIntent {
            job_id: t.job_id,
            file_index: t.file_index,
            root_path: "/source".into(),
            source_name: "data".into(),
            private_name: "1-0".into(),
            root: t.root.clone(),
            parent: t.parent.clone(),
            area: t.area.clone(),
            source: t.stage.clone(),
        };
        let proof = KnownDirectory {
            job_id: t.job_id,
            relative_path: "1/nested".into(),
            object: t.parent.encode(),
            mode: 0o700,
        };
        let mut request = Request {
            version: 2,
            sequence: 1,
            command: Operation::Prepare {
                assignment: Assignment::new(&t, &c),
            },
            source_authorization: None,
            journal_allocations: true,
            recovering_allocations: false,
            known_directories: Vec::new(),
        };
        let without = request_bytes(&mut request).unwrap();
        request.known_directories = vec![proof.clone()];
        assert!(request_bytes(&mut request).unwrap().len() <= 32768);
        assert_eq!(request.known_directories.len(), 1);
        let mut large = proof;
        large.relative_path = "r".repeat(8192);
        request.known_directories = vec![large; mover_store::KNOWN_DIRECTORY_LIMIT];
        assert!(serde_json::to_vec(&request).unwrap().len() > 32768);
        assert_eq!(request_bytes(&mut request).unwrap(), without);
        assert!(request.known_directories.is_empty());
    }
    #[test]
    fn acknowledgement_cannot_grant_an_attached_or_retiring_create() {
        let r = record();
        for phase in [2, 3, 99] {
            let mut wire = Wire::new(&r).unwrap();
            wire.phase = phase;
            assert!(wire.decode().is_err());
        }
    }
    #[test]
    fn ordinary_allocation_exchange_refuses_a_non_durable_chain_ack() {
        for deferred in [true, false] {
            let (mut child, mut peer) = UnixStream::pair().unwrap();
            let server = std::thread::spawn(move || {
                let bytes = child_frame(&mut peer).unwrap().unwrap();
                let request: Envelope = serde_json::from_slice(&bytes).unwrap();
                let ack = Ack {
                    version: 2,
                    sequence: request.sequence,
                    record: None,
                    chain: (!deferred).then(Vec::new),
                    deferred,
                };
                write_frame(&mut peer, &serde_json::to_vec(&ack).unwrap(), EVENT_LIMIT).unwrap();
            });
            let mut sink = ChildSink {
                channel: &mut child,
                sequence: 0,
                recovery: false,
                authorization: record().authorization,
                known_directories: Vec::new(),
                chain: None,
                chain_attempted: false,
            };
            let error = sink
                .exchange(Event::ChainNoCreate { batch: 1 })
                .expect_err("ordinary path must not accept a chain acknowledgement");
            assert!(
                error
                    .to_string()
                    .contains("unexpected deferred acknowledgement")
            );
            server.join().unwrap();
        }
    }
}
