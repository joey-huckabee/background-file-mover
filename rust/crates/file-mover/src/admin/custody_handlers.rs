//! Actual action handlers; the operator channel is a boundary stub, not SQLite.
//! Store tests cover marker preservation. Accepted-record restart stays deferred.
use super::*;
use std::sync::{Mutex, OnceLock, mpsc};

const INSTANCE: &str = "11111111111111111111111111111111";

fn fixture_admin() -> (Arc<Admin>, crate::session::Issued) {
    static RECORD: OnceLock<Vec<u8>> = OnceLock::new();
    let raw = RECORD.get_or_init(|| {
        let password =
            crate::password::Password::new(b"disposable handler fixture".to_vec()).unwrap();
        crate::account::Record::create(INSTANCE, "test-admin".into(), &password)
            .unwrap()
            .encode()
            .unwrap()
            .to_vec()
    });
    let record = crate::account::Record::decode(raw, INSTANCE).unwrap();
    let config = rustls::ServerConfig::builder_with_provider(crate::tls::provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(rustls::server::ResolvesServerCertUsingSni::new()));
    // No listener/handshake: route/session testing needs no certificate or key.
    let admin = Arc::new(Admin {
        acceptor: tokio_rustls::TlsAcceptor::from(Arc::new(config)),
        hosts: vec!["fixture.example".into()],
        origin: "https://fixture.example".into(),
        idle_seconds: 1800,
        sessions: Sessions::new(record, Duration::from_secs(1800)),
        settings: serde_json::json!({}),
        changes: tokio::sync::watch::Sender::new(0),
        streams: Arc::new(tokio::sync::Semaphore::new(STREAMS)),
        document: String::new(),
        csp: String::new(),
        confirm_key: crate::confirmation::Key::generate().unwrap(),
        allow_deletion: false,
    });
    // Mint only a test session. Password verification has separate tests;
    // authorization, CSRF, proof validation and per-occurrence gates are real.
    let now = std::time::Instant::now();
    let ticket = admin.sessions.admit(now, |_| {}).unwrap();
    let issued = admin.sessions.finish_by(ticket, true, now, None).unwrap();
    (admin, issued)
}

fn request(
    admin: &Admin,
    issued: &crate::session::Issued,
    ids: &[i64],
    clear: bool,
) -> http::Request {
    let mut headers = std::collections::BTreeMap::from([
        (
            "cookie".into(),
            format!("{COOKIE}={}", issued.session.as_str()).into_bytes(),
        ),
        ("origin".into(), admin.origin.as_bytes().to_vec()),
        ("mover-csrf-token".into(), issued.csrf.as_bytes().to_vec()),
        ("content-type".into(), b"application/json".to_vec()),
    ]);
    if clear {
        let authorized = admin
            .sessions
            .authorize(
                &issued.session,
                Some(&issued.csrf),
                Activity::Background,
                std::time::Instant::now(),
            )
            .unwrap();
        let scope = crate::confirmation::Scope {
            instance: INSTANCE,
            principal: &authorized.principal,
            generation: authorized.generation,
            action: "clear-history",
            job_ids: ids,
        };
        let (proof, _) = crate::confirmation::issue(
            &admin.confirm_key,
            &scope,
            3,
            crate::confirmation::NO_BINDING,
            crate::now(),
        );
        headers.insert("mover-confirmation".into(), proof.into_bytes());
    } else {
        let epochs = vec!["1"; ids.len()].join(",");
        let payload = format!(
            "{{\"version\":1,\"instance_id\":\"{INSTANCE}\",\"selection_sha256\":\"{}\",\
             \"review_epochs\":[{epochs}],\"reason\":\"Reviewed by test\"}}",
            crate::retry_context::selection_digest(ids),
        );
        headers.insert(
            "mover-retry-context".into(),
            format!("v1.{}", crate::retry_context::base64url(payload.as_bytes())).into_bytes(),
        );
    }
    http::Request {
        head: http::Head {
            method: "POST".into(),
            target: if clear {
                b"/api/v2/admin/jobs/clear-history".to_vec()
            } else {
                b"/api/v2/admin/jobs/retry".to_vec()
            },
            headers,
            consumed: 0,
        },
        body: serde_json::to_vec(&serde_json::json!({"job_ids":ids})).unwrap(),
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Ledger {
    seen: Vec<i64>,
    changed: [bool; 3],
}
struct Operator {
    sender: Option<mpsc::SyncSender<crate::OperatorWork>>,
    thread: Option<std::thread::JoinHandle<()>>,
    ledger: Arc<Mutex<Ledger>>,
}
impl Operator {
    fn new(transient: bool) -> Self {
        let (sender, receiver) = mpsc::sync_channel::<crate::OperatorWork>(8);
        let ledger = Arc::new(Mutex::new(Ledger::default()));
        let view = Arc::clone(&ledger);
        let thread = std::thread::spawn(move || {
            while let Ok((work, reply)) = receiver.recv() {
                let (id, gate, clear) = match work {
                    crate::Observation::RetryScope => {
                        reply
                            .send(crate::observed(serde_json::json!({
                                "instance_id":INSTANCE, "high_water":3,
                            })))
                            .unwrap();
                        continue;
                    }
                    crate::Observation::Retry(o, gate) => {
                        assert_eq!(o.instance_id, INSTANCE);
                        assert_eq!(o.review_epoch, Some(1));
                        assert_eq!(o.principal.len(), 64);
                        (o.job_id, gate, false)
                    }
                    crate::Observation::Clear(id, gate) => (id, gate, true),
                    _ => panic!("unexpected operator action"),
                };
                let mut result = None;
                if gate(&mut || {
                    let mut facts = view.lock().unwrap();
                    facts.seen.push(id);
                    result = Some(if id == 2 {
                        let error = if transient {
                            mover_store::StoreError::CorruptState
                        } else {
                            mover_store::StoreError::Quarantined
                        };
                        if clear {
                            crate::clear_result(id, Err(error))
                        } else {
                            crate::retry_result(id, Err(error))
                        }
                    } else {
                        facts.changed[(id - 1) as usize] = true;
                        if clear {
                            crate::clear_result(id, Ok(mover_store::ClearOutcome::Cleared))
                        } else {
                            crate::retry_result(
                                id,
                                Ok(mover_store::RetryResult {
                                    outcome: mover_store::RetryOutcome::Accepted,
                                    replay: false,
                                }),
                            )
                        }
                    });
                }) {
                    reply.send(result.unwrap()).unwrap();
                } else {
                    reply
                        .send(crate::error(401, "authentication_required", false, None))
                        .unwrap();
                }
            }
        });
        Self {
            sender: Some(sender),
            thread: Some(thread),
            ledger,
        }
    }
    fn snapshot(&self) -> Ledger {
        self.ledger.lock().unwrap().clone()
    }
    fn finish(&mut self) {
        self.sender.take();
        self.thread
            .take()
            .unwrap()
            .join()
            .expect("operator boundary thread");
    }
}
impl Drop for Operator {
    fn drop(&mut self) {
        self.sender.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
async fn invoke(admin: &Arc<Admin>, request: &http::Request, op: &Operator, clear: bool) -> Reply {
    let sender = op.sender.as_ref().unwrap();
    if clear {
        clear_history(admin, request, sender).await
    } else {
        retry(admin, request, sender).await
    }
}
fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
}

#[test]
fn real_retry_and_clear_handlers_skip_middle_quarantine_and_keep_single_conflict() {
    runtime().block_on(async {
        let (admin, issued) = fixture_admin();
        for clear in [false, true] {
            let mut op = Operator::new(false);
            let r = request(&admin, &issued, &[1, 2, 3], clear);
            let reply = invoke(&admin, &r, &op, clear).await;
            assert_eq!(reply.status, if clear { 200 } else { 202 });
            let expected = if clear {
                serde_json::json!({"cleared_count":2,"skipped_count":1})
            } else {
                serde_json::json!({"accepted_count":2,"failed_count":0,"skipped_count":1})
            };
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&reply.body).unwrap(),
                expected
            );
            assert_eq!(
                op.snapshot(),
                Ledger {
                    seen: vec![1, 2, 3],
                    changed: [true, false, true]
                }
            );
            op.finish();
            let mut single = Operator::new(false);
            let r = request(&admin, &issued, &[2], clear);
            let reply = invoke(&admin, &r, &single, clear).await;
            assert_eq!(reply.status, 409);
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&reply.body).unwrap(),
                serde_json::json!({"error":"job_quarantined"})
            );
            assert_eq!(
                single.snapshot(),
                Ledger {
                    seen: vec![2],
                    changed: [false; 3]
                }
            );
            single.finish();
        }
    });
}

#[test]
fn real_retry_and_clear_handlers_refuse_auth_csrf_proof_and_storage_errors() {
    runtime().block_on(async {
        let (admin, issued) = fixture_admin();
        for clear in [false, true] {
            for fault in ["cookie", "csrf", "proof", "storage"] {
                let mut op = Operator::new(true);
                let mut r = request(&admin, &issued, &[1, 2, 3], clear);
                let (status, ledger) = match fault {
                    "cookie" => {
                        r.head.headers.remove("cookie");
                        (401, Ledger::default())
                    }
                    "csrf" => {
                        r.head
                            .headers
                            .insert("mover-csrf-token".into(), b"wrong".to_vec());
                        (403, Ledger::default())
                    }
                    "proof" => {
                        r.head.headers.remove(if clear {
                            "mover-confirmation"
                        } else {
                            "mover-retry-context"
                        });
                        (400, Ledger::default())
                    }
                    _ => (
                        503,
                        Ledger {
                            seen: vec![1, 2],
                            changed: [true, false, false],
                        },
                    ),
                };
                let reply = invoke(&admin, &r, &op, clear).await;
                assert_eq!(reply.status, status, "clear={clear} fault={fault}");
                assert_eq!(op.snapshot(), ledger);
                op.finish();
            }
        }
    });
}
