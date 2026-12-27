//! Actual admin HTTPS listener against the real service binary: account-backed
//! sign-in, cookie/CSRF/Origin rules, global logout, rate limit, restart and
//! audience isolation. Disposable credentials and state only.
use super::*;

const PASSWORD: &str = "disposable admin fixture";

struct Admin {
    port: u16,
}

struct Reply {
    status: u16,
    head: String,
    body: Vec<u8>,
}
impl Reply {
    fn header(&self, name: &str) -> Option<&str> {
        let prefix = format!("{}:", name.to_ascii_lowercase());
        self.head.split("\r\n").find_map(|line| {
            line.to_ascii_lowercase()
                .starts_with(&prefix)
                .then(|| line[prefix.len()..].trim())
        })
    }
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap()
    }
    fn cookie(&self) -> String {
        let set = self.header("set-cookie").expect("Set-Cookie");
        set.split(';').next().unwrap().to_owned()
    }
}

impl Admin {
    fn origin(&self) -> String {
        format!("https://localhost:{}", self.port)
    }
    fn client(&self) -> rustls::StreamOwned<rustls::ClientConnection, std::net::TcpStream> {
        let mut config = ClientConfig::builder_with_provider(tls::provider())
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_root_certificates(roots("ca.der"))
            .with_no_client_auth();
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        config.resumption = Resumption::disabled();
        let address = std::net::SocketAddr::from(([127, 0, 0, 1], self.port));
        let socket = std::net::TcpStream::connect_timeout(
            &address,
            crate::test_support::client_timeout(Duration::from_secs(5)),
        )
        .unwrap();
        socket
            .set_read_timeout(Some(crate::test_support::client_timeout(
                Duration::from_secs(20),
            )))
            .unwrap();
        let connection = rustls::ClientConnection::new(
            Arc::new(config),
            ServerName::try_from("localhost").unwrap(),
        )
        .unwrap();
        rustls::StreamOwned::new(connection, socket)
    }
    /// One request; Err when the server closes without an HTTP reply.
    fn try_raw(&self, bytes: &[u8]) -> Result<Reply, String> {
        let mut stream = self.client();
        let mut out = Vec::new();
        stream
            .write_all(bytes)
            .and_then(|()| stream.flush())
            .and_then(|()| stream.read_to_end(&mut out).map(|_| ()))
            .map_err(crate::test_support::client_error)?;
        let end = out
            .windows(4)
            .position(|b| b == b"\r\n\r\n")
            .ok_or("closed before an HTTP reply")?;
        let head = String::from_utf8(out[..end].to_vec()).unwrap();
        let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
        Ok(Reply {
            status,
            head,
            body: out[end + 4..].to_vec(),
        })
    }
    fn raw(&self, bytes: &[u8]) -> Reply {
        self.try_raw(bytes).expect("complete HTTP reply")
    }
    /// An admitted admin session: TLS handshake finished, no request sent yet.
    fn hold(&self) -> rustls::StreamOwned<rustls::ClientConnection, std::net::TcpStream> {
        let mut stream = self.client();
        while stream.conn.is_handshaking() {
            stream
                .conn
                .complete_io(&mut stream.sock)
                .expect("admitted admin handshake");
        }
        stream
    }
    fn page(&self) -> Vec<u8> {
        format!(
            "GET / HTTP/1.1\r\nHost: localhost:{}\r\nContent-Length: 0\r\n\r\n",
            self.port
        )
        .into_bytes()
    }
    fn call(&self, method: &str, path: &str, headers: &str, body: &[u8]) -> Reply {
        let mut bytes = format!(
            "{method} {path} HTTP/1.1\r\nHost: localhost:{}\r\nContent-Length: {}\r\n{headers}\r\n",
            self.port,
            body.len()
        )
        .into_bytes();
        bytes.extend_from_slice(body);
        self.raw(&bytes)
    }
    fn login(&self, username: &str, password: &str) -> Reply {
        let body = serde_json::to_vec(&json!({"username":username,"password":password})).unwrap();
        self.call(
            "POST",
            "/api/v2/admin/login",
            &format!(
                "Origin: {}\r\nContent-Type: application/json\r\n",
                self.origin()
            ),
            &body,
        )
    }
    fn session(&self, cookie: &str, extra: &str) -> Reply {
        self.call(
            "GET",
            "/api/v2/admin/session",
            &format!("Cookie: {cookie}\r\n{extra}"),
            &[],
        )
    }
    fn session_path(&self, path: &str, cookie: &str, extra: &str) -> Reply {
        self.call("GET", path, &format!("Cookie: {cookie}\r\n{extra}"), &[])
    }
    fn logout(&self, cookie: &str, extra: &str) -> Reply {
        self.call(
            "POST",
            "/api/v2/admin/logout",
            &format!("Cookie: {cookie}\r\n{extra}"),
            &[],
        )
    }
}

// Keep a colliding candidate bound until its replacement is selected, so the
// OS cannot hand the same ephemeral port straight back to us.
fn distinct_admin_listener(
    producer_port: u16,
    candidate: std::net::TcpListener,
) -> std::net::TcpListener {
    if candidate.local_addr().unwrap().port() != producer_port {
        return candidate;
    }
    let replacement = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    assert_ne!(replacement.local_addr().unwrap().port(), producer_port);
    drop(candidate);
    replacement
}

#[test]
fn admin_port_selection_rejects_the_stopped_producers_port() {
    let candidate = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let producer_port = candidate.local_addr().unwrap().port();
    // Force the exact collision rather than relying on ephemeral-port luck.
    let selected = distinct_admin_listener(producer_port, candidate);
    assert_ne!(selected.local_addr().unwrap().port(), producer_port);

    // An already distinct candidate is retained, not needlessly replaced.
    let candidate = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let expected = candidate.local_addr().unwrap();
    let retained = distinct_admin_listener(selected.local_addr().unwrap().port(), candidate);
    assert_eq!(retained.local_addr().unwrap(), expected);
}

/// Native HTTPS fixture plus a provisioned account and a separate admin listener.
fn admin_fixture() -> (Fixture, Admin) {
    admin_fixture_with(true)
}

/// `https` selects the producer transport (native HTTPS or loopback HTTP).
fn admin_fixture_with(https: bool) -> (Fixture, Admin) {
    let mut f = Fixture::new(https);
    f.initialize();
    f.start(); // Records the active source pairing required by account commands.
    f.stop();
    let accounts = f.root.join("accounts");
    let credentials = f.root.join("admin-credentials");
    for dir in [&accounts, &credentials] {
        fs::create_dir(dir).unwrap();
        mode(dir, 0o700);
    }
    for name in ["server.der", "server.key.der", "ca.der"] {
        fs::write(credentials.join(name), fixture(name)).unwrap();
        mode(
            &credentials.join(name),
            if name.ends_with("key.der") {
                0o600
            } else {
                0o400
            },
        );
    }
    let admin_listener = distinct_admin_listener(
        f.address.port(),
        std::net::TcpListener::bind("127.0.0.1:0").unwrap(),
    );
    let port = admin_listener.local_addr().unwrap().port();
    f.config["admin_ingress"] = json!({
        "bind": format!("127.0.0.1:{port}"),
        "authority": format!("localhost:{port}"),
        "server_certificates": [credentials.join("server.der")],
        "server_key": credentials.join("server.key.der"),
        "server_ca_certificates": [credentials.join("ca.der")],
        "account_directory": accounts,
    });
    f.save();
    drop(admin_listener); // Release for the real service; the configured ports differ.
    // No account yet: startup refuses before any listener is ready.
    let refusal = f.refuse();
    assert!(refusal.contains("provisioned admin account"), "{refusal}");
    // Readable form: names the configuration field; no Rust debug quoting.
    assert!(
        refusal.contains("file-mover: admin_ingress.account_directory:"),
        "{refusal}"
    );
    assert!(
        !refusal.contains("\\\"") && !refusal.contains("Error: "),
        "{refusal}"
    );
    let input = json!({"username":"admin","password":PASSWORD,"confirm_password":PASSWORD});
    let mut child = f
        .command()
        .arg("--admin-account-init")
        .arg(f.root.join("config.json"))
        .arg("--account-dir")
        .arg(&accounts)
        .arg("--stdin")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&serde_json::to_vec(&input).unwrap())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}");
    f.start();
    (f, Admin { port })
}

#[test]
fn admin_https_login_session_logout_and_boundary_precedence() {
    let _suite = crate::test_support::enter();
    let (mut f, a) = admin_fixture();

    // Fixed offline document with strict headers.
    let page = a.call("GET", "/", "", &[]);
    assert_eq!(page.status, 200);
    assert_eq!(
        page.header("content-type"),
        Some("text/html; charset=utf-8")
    );
    assert_eq!(page.header("cache-control"), Some("no-store"));
    assert_eq!(page.header("x-content-type-options"), Some("nosniff"));
    let csp = page.header("content-security-policy").unwrap();
    assert!(csp.starts_with("default-src 'none'") && !csp.contains("unsafe"));
    assert!(String::from_utf8_lossy(&page.body).contains("Sign in to File Mover"));
    assert_eq!(a.call("POST", "/", "", &[]).status, 405);

    // Unauthenticated session read.
    let none = a.call("GET", "/api/v2/admin/session", "", &[]);
    assert_eq!(none.status, 401);
    assert_eq!(none.json(), json!({"error":"authentication_required"}));

    // Login boundary checks precede credential work (no rate-limit attempt used).
    let body = serde_json::to_vec(&json!({"username":"admin","password":PASSWORD})).unwrap();
    let json_type = "Content-Type: application/json\r\n";
    for origin in [
        String::new(),
        "Origin: null\r\n".into(),
        "Origin: https://evil.example\r\n".into(),
        format!("Origin: http://localhost:{}\r\n", a.port),
    ] {
        let r = a.call(
            "POST",
            "/api/v2/admin/login",
            &format!("{origin}{json_type}"),
            &body,
        );
        assert_eq!(r.status, 403, "{origin}");
        assert_eq!(r.json(), json!({"error":"admin_request_forbidden"}));
    }
    let origin = format!("Origin: {}\r\n", a.origin());
    let r = a.call(
        "POST",
        "/api/v2/admin/login",
        &format!("{origin}Content-Type: text/plain\r\n"),
        &body,
    );
    assert_eq!(r.status, 415);
    for bad in [
        b"not json".as_slice(),
        br#"{"username":"admin"}"#,
        br#"{"username":"admin","password":"x","extra":1}"#,
        br#"{"username":"","password":"x"}"#,
    ] {
        let r = a.call(
            "POST",
            "/api/v2/admin/login",
            &format!("{origin}{json_type}"),
            bad,
        );
        assert_eq!(r.status, 400);
        assert_eq!(r.json(), json!({"error":"invalid_json"}));
    }

    // Wrong password: exact generic message (attempt 1).
    let wrong = a.login("admin", "wrong");
    assert_eq!(wrong.status, 401);
    assert_eq!(
        wrong.json(),
        json!({"error":"invalid_credentials","message":"Invalid username or password."})
    );
    assert!(wrong.header("set-cookie").is_none());

    // Correct login (attempt 2).
    let ok = a.login("admin", PASSWORD);
    assert_eq!(ok.status, 200);
    assert_eq!(ok.json(), json!({"authenticated":true}));
    assert_eq!(ok.header("cache-control"), Some("no-store"));
    let set = ok.header("set-cookie").unwrap();
    assert!(set.starts_with("__Host-mover_admin="));
    assert!(set.ends_with("; Secure; HttpOnly; Path=/; SameSite=Strict"));
    assert!(!set.contains("Domain") && !set.contains("Expires") && !set.contains("Max-Age"));
    let csrf = ok.header("mover-csrf-token").unwrap().to_owned();
    assert_eq!(csrf.len(), 64);
    let cookie = ok.cookie();
    assert!(!String::from_utf8_lossy(&ok.body).contains(&csrf));

    // Session read returns the same CSRF and the configured timeout.
    let s = a.session(&cookie, "");
    assert_eq!(s.status, 200);
    assert_eq!(
        s.json(),
        json!({"authenticated":true,"inactivity_timeout_seconds":1800,"data_deletion_enabled":false})
    );
    assert_eq!(s.header("mover-csrf-token"), Some(csrf.as_str()));

    // Marked deliberate read: CSRF required; supplied Origin/Fetch-Metadata must match.
    let marker = "Mover-Admin-Activity: interaction\r\n";
    assert_eq!(a.session(&cookie, marker).status, 403);
    let with_csrf = format!("{marker}Mover-CSRF-Token: {csrf}\r\n");
    assert_eq!(
        a.session(
            &cookie,
            &format!("{with_csrf}Origin: https://evil.example\r\n")
        )
        .status,
        403
    );
    assert_eq!(
        a.session(
            &cookie,
            &format!("{with_csrf}Sec-Fetch-Site: cross-site\r\n")
        )
        .status,
        403
    );
    assert_eq!(
        a.session(
            &cookie,
            &format!("{with_csrf}Sec-Fetch-Site: same-origin\r\n")
        )
        .status,
        200
    );
    assert_eq!(
        a.session(&cookie, "Mover-Admin-Activity: other\r\n").status,
        400
    );

    // Second, independent session (attempt 3).
    let other = a.login("admin", PASSWORD);
    assert_eq!(other.status, 200);
    let other_cookie = other.cookie();
    let other_csrf = other.header("mover-csrf-token").unwrap().to_owned();
    assert_ne!(other_cookie, cookie);

    // Admitted producer work before global logout must finish afterwards.
    prepare_payload(&f);
    let input = f.input();
    assert_eq!(f.https("POST", "/api/v2/jobs", "", &input).0, 202);

    // Logout: authentication first, then Origin and session-bound CSRF.
    assert_eq!(a.logout("__Host-mover_admin=00", &origin).status, 401);
    assert_eq!(
        a.logout(&cookie, &format!("Mover-CSRF-Token: {csrf}\r\n"))
            .status,
        403
    );
    assert_eq!(
        a.logout(
            &cookie,
            &format!("{origin}Mover-CSRF-Token: {other_csrf}\r\n")
        )
        .status,
        403,
        "session-swapped CSRF must fail"
    );
    let out = a.logout(&cookie, &format!("{origin}Mover-CSRF-Token: {csrf}\r\n"));
    assert_eq!(out.status, 204);
    assert!(out.body.is_empty());
    assert_eq!(
        out.header("set-cookie"),
        Some("__Host-mover_admin=; Max-Age=0; Secure; HttpOnly; Path=/; SameSite=Strict")
    );
    for c in [&cookie, &other_cookie] {
        assert_eq!(a.session(c, "").status, 401, "logout revokes every session");
    }
    wait_commit(&f);

    // Target authority, forwarded identity and unimplemented routes.
    let wrong_host = a.raw(b"GET / HTTP/1.1\r\nHost: evil.example\r\nContent-Length: 0\r\n\r\n");
    assert_eq!(wrong_host.status, 403);
    // A browser page load gets directions to the configured address only.
    assert_eq!(
        wrong_host.header("content-type"),
        Some("text/html; charset=utf-8")
    );
    assert!(wrong_host.header("content-security-policy").is_some());
    let page = String::from_utf8(wrong_host.body.clone()).unwrap();
    assert!(
        page.contains(&format!("https://localhost:{}/", a.port)),
        "{page}"
    );
    assert!(!page.contains("evil.example"));
    // API calls under a wrong address keep the JSON refusal.
    let api = a.raw(
        b"GET /api/v2/admin/session HTTP/1.1\r\nHost: evil.example\r\nContent-Length: 0\r\n\r\n",
    );
    assert_eq!(api.status, 403);
    assert_eq!(api.json(), json!({"error":"admin_request_forbidden"}));
    assert_eq!(
        a.call("GET", "/", "X-Forwarded-For: 10.0.0.1\r\n", &[])
            .status,
        400
    );
    // Read routes exist since increment131 and require a session.
    for path in [
        "/api/v2/jobs/1",
        "/api/v2/admin/jobs",
        "/api/v2/admin/settings",
        "/api/v2/retention",
        "/api/v2/jobs/1/retention",
    ] {
        assert_eq!(a.call("GET", path, "", &[]).status, 401, "{path}");
    }
    for path in ["/api/v2/jobs", "/healthz", "/index.html"] {
        let r = a.call("GET", path, "", &[]);
        assert_eq!(r.status, 404, "{path}");
        assert_eq!(r.json(), json!({"error":"not_found"}));
    }

    // Producer and private operator audiences never serve admin routes.
    let producer = f.https("POST", "/api/v2/admin/login", "", &json!({}));
    assert_eq!(producer.0, 403);
    assert_ne!(f.operator("/api/v2/admin/session").0, 200);

    // Rolling limit: two more wrong attempts reach five; then even correct ones wait.
    assert_eq!(a.login("admin", "wrong").status, 401);
    assert_eq!(a.login("someone", "wrong").status, 401);
    let limited = a.login("admin", PASSWORD);
    assert_eq!(limited.status, 429);
    assert_eq!(limited.header("retry-after"), Some("60"));
    assert_eq!(limited.json(), json!({"error":"rate_limited"}));

    // Restart: empty session map and limiter; earlier sessions stay invalid.
    f.stop();
    f.start();
    let fresh = a.login("admin", PASSWORD);
    assert_eq!(fresh.status, 200);
    let fresh_cookie = fresh.cookie();
    f.stop();
    f.start();
    assert_eq!(a.session(&fresh_cookie, "").status, 401);

    // Logs never contain passwords or session secrets.
    let log = fs::read_to_string(f.root.join("service.log")).unwrap();
    for secret in [PASSWORD, &csrf, &cookie[19..], &fresh_cookie[19..]] {
        assert!(!log.contains(secret));
    }
    f.stop();
}

#[test]
fn invalid_admin_configuration_refuses_before_listening() {
    let _suite = crate::test_support::enter();
    let (mut f, _) = admin_fixture();
    f.stop();
    let good = f.config["admin_ingress"].clone();
    let port = f.address.port();
    for (field, value) in [
        // Producer listener reused.
        ("bind", json!(format!("127.0.0.1:{port}"))),
        // Authority port differs from bind.
        ("authority", json!("localhost:1")),
        // Account directory inside state.
        ("account_directory", json!(f.root.join("state/accounts"))),
    ] {
        f.config["admin_ingress"] = good.clone();
        f.config["admin_ingress"][field] = value;
        f.save();
        f.refuse();
    }
    f.config["admin_ingress"] = good;
    f.save();
    f.start();
    f.stop();
}

#[test]
fn admin_paths_under_retained_payload_roots_refuse_before_credential_io() {
    let _suite = crate::test_support::enter();
    let (mut f, _) = admin_fixture();
    prepare_payload(&f);
    let input = f.input();
    assert_eq!(f.https("POST", "/api/v2/jobs", "", &input).0, 202);
    wait_commit(&f);
    f.stop();
    let committed = f.root.join(format!("destination/{UUID}"));
    let snapshot = |dir: &Path| -> Vec<(PathBuf, Vec<u8>)> {
        let mut out = Vec::new();
        for e in fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_file() {
                out.push((p.clone(), fs::read(&p).unwrap()));
            }
        }
        out.sort();
        out
    };
    let before = snapshot(&committed);
    assert!(!before.is_empty());
    let good = f.config.clone();
    // The tracked destination is no longer configured but still retained in state.
    f.config["destination_root"] = json!(f.root.join("different-destination"));
    let retained = f.root.join("destination/admin-tls");
    f.config["admin_ingress"]["server_certificates"] = json!([retained.join("server.der")]);
    f.config["admin_ingress"]["server_key"] = json!(retained.join("server.key.der"));
    f.config["admin_ingress"]["server_ca_certificates"] = json!([retained.join("ca.der")]);
    f.save();
    let text = f.refuse();
    assert!(
        text.contains("admin credentials overlap payload scope"),
        "{text}"
    );
    assert!(!retained.exists());
    f.config = good.clone();
    f.config["destination_root"] = json!(f.root.join("different-destination"));
    f.config["admin_ingress"]["account_directory"] = json!(f.root.join("destination/accounts"));
    f.save();
    let text = f.refuse();
    assert!(
        text.contains("admin account directory overlaps payload scope"),
        "{text}"
    );
    assert_eq!(snapshot(&committed), before);
    f.config = good;
    f.save();
    f.start();
    f.stop();
}

#[test]
fn admin_connection_flood_does_not_starve_producer_or_operator() {
    let _suite = crate::test_support::enter();
    let (mut f, a) = admin_fixture();
    /// Stops and joins every flood thread on success or unwind; never detaches.
    struct Flood {
        stop: Arc<std::sync::atomic::AtomicBool>,
        threads: Vec<std::thread::JoinHandle<u64>>,
    }
    impl Flood {
        fn finish(&mut self) -> u64 {
            self.stop.store(true, Ordering::Relaxed);
            self.threads.drain(..).map(|t| t.join().unwrap_or(0)).sum()
        }
    }
    impl Drop for Flood {
        fn drop(&mut self) {
            self.finish();
        }
    }
    let address = std::net::SocketAddr::from(([127, 0, 0, 1], a.port));
    // Guard exists before the first spawn, so partial startup also joins.
    let mut flood = Flood {
        stop: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        threads: Vec::with_capacity(4),
    };
    for _ in 0..4 {
        let stop = flood.stop.clone();
        flood.threads.push(std::thread::spawn(move || {
            let mut opened = 0_u64;
            while !stop.load(Ordering::Relaxed) {
                if std::net::TcpStream::connect_timeout(&address, Duration::from_millis(200))
                    .is_ok()
                {
                    opened += 1;
                }
            }
            opened
        }));
    }
    std::thread::sleep(Duration::from_millis(300));
    let host = format!("localhost:{}", f.address.port());
    for _ in 0..5 {
        let started = Instant::now();
        let reply = f
            .tls(
                Some("client"),
                &rustls::version::TLS13,
                &request("GET", "/api/v2/jobs", &host, "", &[]),
            )
            .expect("producer accepted during admin flood");
        assert_eq!(reply.0, 405);
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(f.operator("/healthz").0, 200);
    }
    let opened = flood.finish();
    assert!(opened > 20, "flood must actually have run: {opened}");
    // Admin recovers after the flood. Connections still queued when the flood
    // stopped may each hold an admin slot until the 5 s handshake deadline.
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        match a.try_raw(&a.page()) {
            Ok(reply) => {
                assert_eq!(reply.status, 200);
                break;
            }
            Err(_) => assert!(
                Instant::now() < until,
                "admin did not recover after the flood"
            ),
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    f.stop();
}

#[test]
fn admin_history_pages_and_detail_match_operator_status() {
    let _suite = crate::test_support::enter();
    let (mut f, a) = admin_fixture();
    // Two committed jobs with distinct recording UUIDs.
    prepare_payload(&f);
    let first = f.input();
    assert_eq!(f.https("POST", "/api/v2/jobs", "", &first).0, 202);
    wait_commit(&f);
    let second_uuid = "6f1c2c1e-9d2b-4e8a-a7f1-2b5d3c4e5f60";
    fs::create_dir_all(f.root.join("source/current/sub")).unwrap();
    fs::write(f.root.join("source/current/a"), b"alpha2").unwrap();
    fs::write(f.root.join("source/current/sub/b"), b"bravo2!!").unwrap();
    let mut second = f.input();
    second["recording_id"] = json!(second_uuid);
    second["expected_sizes_bytes"] = json!({"a":"6","sub/b":"8"});
    assert_eq!(f.https("POST", "/api/v2/jobs", "", &second).0, 202);
    let until = Instant::now() + Duration::from_secs(15);
    while f.operator("/api/v2/jobs/2").1["state"] != "Committed" {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(20));
    }

    // Unauthenticated reads disclose nothing.
    for path in [
        "/api/v2/admin/jobs",
        "/api/v2/jobs/1",
        "/api/v2/admin/settings",
    ] {
        let r = a.call("GET", path, "", &[]);
        assert_eq!(r.status, 401, "{path}");
        assert_eq!(r.json(), json!({"error":"authentication_required"}));
    }
    let ok = a.login("admin", PASSWORD);
    let cookie = ok.cookie();
    let csrf = ok.header("mover-csrf-token").unwrap().to_owned();
    let get = |path: &str, extra: &str| a.session_path(path, &cookie, extra);

    // Full page.
    let page = get("/api/v2/admin/jobs", "");
    assert_eq!(page.status, 200);
    assert_eq!(page.header("cache-control"), Some("no-store"));
    let body = page.json();
    assert_eq!(body["next_cursor"], Value::Null);
    assert_eq!(body["confirmation"], Value::Null);
    let items = body["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    let instance = items[0]["retry_review"]["instance_id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(instance.len(), 32);
    assert_eq!(
        items[0],
        json!({"job_id":"1","generator_id":"recorder","recording_id":UUID,"state":"Committed",
            "condition":"Committed","source_paths_released":true,
            "retry_review":{"instance_id":instance,"job_id":"1","review_epoch":null},
            "cancellation":{"state":"NotRequested","requested_at":null,"stopped_at":null},
            "deletion":null,
            "files_total":2,"files_delivered":2,"measured_bytes":"12","unmeasured_files":0,
            "source_folder":"current","destination_folder":UUID,"transfer_mode":"Copy",
            "source_cleanup_failed":false})
    );
    assert_eq!(items[1]["job_id"], "2");
    assert_eq!(items[1]["recording_id"], second_uuid);

    // Cursor pagination, ascending, bound to this instance.
    let one = get("/api/v2/admin/jobs?limit=1", "").json();
    assert_eq!(one["items"].as_array().unwrap().len(), 1);
    assert_eq!(one["items"][0]["job_id"], "1");
    let cursor = one["next_cursor"].as_str().unwrap().to_owned();
    let next = get(&format!("/api/v2/admin/jobs?limit=1&cursor={cursor}"), "").json();
    assert_eq!(next["items"][0]["job_id"], "2");
    assert_eq!(next["next_cursor"], Value::Null);
    let foreign = get(
        &format!("/api/v2/admin/jobs?cursor=c1.{}.a.1", "f".repeat(32)),
        "",
    );
    assert_eq!(foreign.status, 400);
    assert_eq!(foreign.json(), json!({"error":"invalid_cursor"}));
    // Newest first; a cursor only continues the order it was issued for.
    let desc = get("/api/v2/admin/jobs?order=desc&limit=1", "").json();
    assert_eq!(desc["items"][0]["job_id"], "2");
    let desc_cursor = desc["next_cursor"].as_str().unwrap().to_owned();
    let older = get(
        &format!("/api/v2/admin/jobs?order=desc&limit=1&cursor={desc_cursor}"),
        "",
    )
    .json();
    assert_eq!(older["items"][0]["job_id"], "1");
    assert_eq!(older["next_cursor"], Value::Null);
    let mixed = get(&format!("/api/v2/admin/jobs?cursor={desc_cursor}"), "");
    assert_eq!(mixed.json(), json!({"error":"invalid_cursor"}));

    // Read-only settings: configuration and certificate summaries, no secrets.
    let settings = get("/api/v2/admin/settings", "");
    assert_eq!(settings.status, 200);
    assert_eq!(settings.header("cache-control"), Some("no-store"));
    let s = settings.json();
    assert_eq!(s["transfers"]["generator_id"], "recorder");
    assert_eq!(s["transfers"]["transfer_mode"], "Copy");
    assert_eq!(s["producer"]["transport"], "HTTPS");
    assert_eq!(
        s["producer"]["approved_clients"][0]["sha256"],
        mover_fs::sha256_hex(&fixture("client.der"))
    );
    assert_eq!(s["dashboard"]["authority"], format!("localhost:{}", a.port));
    let server = &s["dashboard"]["certificates"][0];
    assert_eq!(server["role"], "Server certificate");
    let not_after = server["not_after"].as_str().expect("expiry read from DER");
    assert!(
        not_after.len() == 20 && not_after.ends_with('Z'),
        "{not_after}"
    );
    let text = settings.body.clone();
    let key = fs::read(f.root.join("admin-credentials/server.key.der")).unwrap();
    assert!(!text.windows(16).any(|w| key.windows(16).any(|k| k == w)));
    assert!(!String::from_utf8_lossy(&text).contains("argon2"));
    assert_eq!(
        a.call(
            "POST",
            "/api/v2/admin/settings",
            &format!("Cookie: {cookie}\r\n"),
            &[]
        )
        .status,
        405
    );

    for (query, code) in [
        ("limit=0", "invalid_http"),
        ("limit=1&limit=1", "invalid_http"),
        ("state=Committed", "invalid_http"),
        ("cursor=bogus", "invalid_cursor"),
        // Confirmation mode: cancel and clear-history only (delete-data later).
        ("confirm_action=delete-data&job_ids=1", "invalid_selection"),
        (
            "limit=5&confirm_action=cancel&job_ids=1",
            "invalid_selection",
        ),
    ] {
        let r = get(&format!("/api/v2/admin/jobs?{query}"), "");
        assert_eq!(r.status, 400, "{query}");
        assert_eq!(r.json()["error"], code, "{query}");
    }
    assert_eq!(
        a.call(
            "POST",
            "/api/v2/admin/jobs",
            &format!("Cookie: {cookie}\r\n"),
            &[]
        )
        .status,
        405
    );

    // Detail is exactly the operator's status for the same job.
    let detail = get("/api/v2/jobs/1", "");
    assert_eq!(detail.status, 200);
    assert_eq!(detail.json(), f.operator("/api/v2/jobs/1").1);
    assert_eq!(
        get("/api/v2/jobs/999", "").json(),
        json!({"error":"not_found"})
    );
    assert_eq!(get("/api/v2/jobs/999", "").status, 404);
    assert_eq!(
        get("/api/v2/jobs/01", "").json(),
        json!({"error":"invalid_job_id"})
    );
    for path in [
        "/api/v2/jobs/1/resume",
        "/api/v2/jobs/1/reset-missing",
        "/api/v2/jobs/1?x=1",
        "/api/v2/retention?x=1",
    ] {
        assert_eq!(get(path, "").status, 404, "{path}");
    }

    // Retention: per-job identical to the operator; global identical except the
    // cached source-space sample age, which advances between two reads.
    let job = get("/api/v2/jobs/1/retention", "");
    assert_eq!(job.status, 200);
    assert_eq!(job.json(), f.operator("/api/v2/jobs/1/retention").1);
    assert_eq!(job.json()["details"]["scope"], "Job");
    let mut admin_global = get("/api/v2/retention", "").json();
    let mut operator_global = f.operator("/api/v2/retention").1;
    for v in [&mut admin_global, &mut operator_global] {
        v["details"]["source_space_admission"]["sample_age_ms"] = Value::Null;
    }
    assert_eq!(admin_global, operator_global);
    assert_eq!(admin_global["details"]["scope"], "Global");
    assert_eq!(admin_global["details"]["retained_jobs"], 2);
    assert_eq!(admin_global["details"]["filesystem_inspected"], false);
    assert_eq!(get("/api/v2/jobs/999/retention", "").status, 404);
    assert_eq!(
        get("/api/v2/jobs/01/retention", "").json(),
        json!({"error":"invalid_job_id"})
    );
    assert_eq!(
        a.call(
            "POST",
            "/api/v2/retention",
            &format!("Cookie: {cookie}\r\n"),
            &[]
        )
        .status,
        405
    );

    // Deliberate reads need the session CSRF token.
    let marker = "Mover-Admin-Activity: interaction\r\n";
    assert_eq!(get("/api/v2/admin/jobs", marker).status, 403);
    assert_eq!(
        get(
            "/api/v2/jobs/1",
            &format!("{marker}Mover-CSRF-Token: {csrf}\r\n")
        )
        .status,
        200
    );

    // After global logout nothing is readable with the old cookie.
    let origin = format!("Origin: {}\r\n", a.origin());
    assert_eq!(
        a.logout(&cookie, &format!("{origin}Mover-CSRF-Token: {csrf}\r\n"))
            .status,
        204
    );
    assert_eq!(get("/api/v2/admin/jobs", "").status, 401);
    assert_eq!(get("/api/v2/jobs/1", "").status, 401);
    assert_eq!(get("/api/v2/retention", "").status, 401);
    assert_eq!(get("/api/v2/jobs/1/retention", "").status, 401);
    f.stop();
}

#[test]
fn several_admin_connections_are_served_and_the_operator_keeps_its_slot() {
    let _suite = crate::test_support::enter();
    let (mut f, a) = admin_fixture();
    // Held sessions stay admitted until the server's 5 s request deadline, so
    // every check below runs well inside that window.
    let started = Instant::now();
    let held: Vec<_> = (0..3).map(|_| a.hold()).collect();
    // A fourth concurrent browser connection is served.
    assert_eq!(a.raw(&a.page()).status, 200);
    let fourth = a.hold();
    // All four admin slots held: a fifth is closed without any HTTP reply.
    assert!(a.try_raw(&a.page()).is_err());
    // The private operator socket keeps its reserved slot.
    assert_eq!(f.operator("/healthz").0, 200);
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "test window exceeded"
    );
    drop(held);
    drop(fourth);
    // Released sessions free their slots.
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        match a.try_raw(&a.page()) {
            Ok(reply) => {
                assert_eq!(reply.status, 200);
                break;
            }
            Err(_) => assert!(Instant::now() < until, "admin slots not released"),
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    f.stop();
}

#[test]
fn producer_and_admin_load_cannot_take_the_operator_slot() {
    let _suite = crate::test_support::enter();
    // Loopback HTTP producers hold only connection permits (no TLS workers), so
    // six producers plus one admin session fill the 7-slot network budget.
    let (mut f, a) = admin_fixture_with(false);
    let started = Instant::now();
    let producers: Vec<_> = (0..6)
        .map(|_| {
            let mut s = std::net::TcpStream::connect(f.address).unwrap();
            // A partial request keeps the server reading (5 s request deadline).
            s.write_all(b"POST /api/v2/jobs HTTP/1.1\r\n").unwrap();
            s
        })
        .collect();
    std::thread::sleep(Duration::from_millis(300)); // let the accept loop admit them
    let admin = a.hold();
    // Network budget full: another admin connection is refused without a reply,
    // where the global budget alone would have admitted it into the last slot.
    assert!(a.try_raw(&a.page()).is_err());
    // The reserved global slot still serves the private operator.
    assert_eq!(f.operator("/healthz").0, 200);
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "test window exceeded"
    );
    drop(admin);
    drop(producers);
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        match a.try_raw(&a.page()) {
            Ok(reply) => {
                assert_eq!(reply.status, 200);
                break;
            }
            Err(_) => assert!(Instant::now() < until, "slots not released"),
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    f.stop();
}

/// Open an event stream; returns the connection after the response head.
fn open_events(
    a: &Admin,
    cookie: &str,
    extra: &str,
) -> (
    rustls::StreamOwned<rustls::ClientConnection, std::net::TcpStream>,
    String,
) {
    let mut stream = a.client();
    stream
        .write_all(
            format!(
                "GET /api/v2/admin/events HTTP/1.1\r\nHost: localhost:{}\r\nCookie: {cookie}\r\n{extra}\r\n",
                a.port
            )
            .as_bytes(),
        )
        .unwrap();
    stream.flush().unwrap();
    let text = read_until(&mut stream, "\r\n\r\n", Duration::from_secs(5));
    (stream, text)
}

/// Read until `needle` appears or the deadline passes; returns all text read.
fn read_until(
    stream: &mut rustls::StreamOwned<rustls::ClientConnection, std::net::TcpStream>,
    needle: &str,
    within: Duration,
) -> String {
    let until = Instant::now() + within;
    let mut seen = Vec::new();
    let mut buf = [0_u8; 1024];
    stream
        .sock
        .set_read_timeout(Some(Duration::from_millis(200)))
        .unwrap();
    while Instant::now() < until {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                seen.extend_from_slice(&buf[..n]);
                if String::from_utf8_lossy(&seen).contains(needle) {
                    break;
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(_) => break,
        }
    }
    String::from_utf8_lossy(&seen).into_owned()
}

#[test]
fn live_event_stream_signals_changes_and_closes_on_sign_out() {
    let _suite = crate::test_support::enter();
    let (mut f, a) = admin_fixture();
    // No session: refused before any stream.
    let none = a.call("GET", "/api/v2/admin/events", "", &[]);
    assert_eq!(none.status, 401);
    let ok = a.login("admin", PASSWORD);
    let cookie = ok.cookie();
    let csrf = ok.header("mover-csrf-token").unwrap().to_owned();
    // Cross-site embedding is refused.
    let foreign = a.call(
        "GET",
        "/api/v2/admin/events",
        &format!("Cookie: {cookie}\r\nOrigin: https://evil.example\r\n"),
        &[],
    );
    assert_eq!(foreign.status, 403);

    let (mut first, head) = open_events(&a, &cookie, "");
    assert!(head.starts_with("HTTP/1.1 200 OK"), "{head}");
    assert!(head.contains("Content-Type: text/event-stream"), "{head}");
    assert!(head.contains("Cache-Control: no-store"), "{head}");
    // The ready event may arrive in the same read as the head.
    let text = head.clone() + &read_until(&mut first, "event: ready", Duration::from_secs(5));
    assert!(text.contains("event: ready"), "{text}");

    // A second stream fits; a third is refused; requests and operator still work.
    let (mut second, head2) = open_events(&a, &cookie, "");
    assert!(head2.starts_with("HTTP/1.1 200 OK"), "{head2}");
    let text2 = head2.clone() + &read_until(&mut second, "event: ready", Duration::from_secs(5));
    assert!(text2.contains("event: ready"), "{text2}");
    let third = a.call(
        "GET",
        "/api/v2/admin/events",
        &format!("Cookie: {cookie}\r\n"),
        &[],
    );
    assert_eq!(third.status, 503);
    assert_eq!(third.json(), json!({"error":"service_busy"}));
    for _ in 0..4 {
        assert_eq!(a.raw(&a.page()).status, 200);
    }
    assert_eq!(f.operator("/healthz").0, 200);

    // A real state change reaches the open stream.
    prepare_payload(&f);
    let input = f.input();
    assert_eq!(f.https("POST", "/api/v2/jobs", "", &input).0, 202);
    let text = read_until(&mut first, "event: changed", Duration::from_secs(10));
    assert!(text.contains("event: changed"), "{text}");
    assert!(text.contains("\"version\":"), "{text}");
    wait_commit(&f);

    // Global sign-out closes every stream with a signed-out event.
    let origin = format!("Origin: {}\r\n", a.origin());
    assert_eq!(
        a.logout(&cookie, &format!("{origin}Mover-CSRF-Token: {csrf}\r\n"))
            .status,
        204
    );
    for stream in [&mut first, &mut second] {
        let text = read_until(stream, "event: signed-out", Duration::from_secs(5));
        assert!(text.contains("event: signed-out"), "{text}");
    }
    // Streams released: a new session can open one again.
    let again = a.login("admin", PASSWORD).cookie();
    let (_third, head3) = open_events(&a, &again, "");
    assert!(head3.starts_with("HTTP/1.1 200 OK"), "{head3}");
    f.stop();
}

/// Canonical `Mover-Retry-Context` value for test requests (mirrors the contract).
fn retry_header(instance: &str, ids: &[i64], epochs: &[Option<u32>], reason: &str) -> String {
    let mut frame = b"BFM-RETRY-SELECTION\0v1\0".to_vec();
    frame.extend_from_slice(&(ids.len() as u16).to_be_bytes());
    for id in ids {
        frame.extend_from_slice(&id.to_be_bytes());
    }
    let epochs: Vec<String> = epochs
        .iter()
        .map(|e| e.map_or("null".into(), |v| v.to_string()))
        .collect();
    let payload = format!(
        "{{\"version\":1,\"instance_id\":\"{instance}\",\"selection_sha256\":\"{}\",\"review_epochs\":[{}],\"reason\":\"{}\"}}",
        mover_fs::sha256_hex(&frame),
        epochs.join(","),
        reason.replace('\\', "\\\\").replace('"', "\\\"")
    );
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::from("v1.");
    for chunk in payload.as_bytes().chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..=chunk.len() {
            out.push(A[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}

#[test]
fn admin_retry_delivers_a_reviewed_job_and_replays_its_receipt() {
    let _suite = crate::test_support::enter();
    let (mut f, a) = admin_fixture();
    // A foreign file at the final destination makes delivery fail for real.
    prepare_payload(&f);
    let collision = f.root.join(format!("destination/{UUID}"));
    fs::create_dir(&collision).unwrap();
    fs::write(collision.join("a"), b"foreign").unwrap();
    assert_eq!(f.https("POST", "/api/v2/jobs", "", &f.input()).0, 202);
    let until = Instant::now() + Duration::from_secs(15);
    while f.operator("/api/v2/jobs/1").1["details"]["delivery_retry"]["failures"]
        .as_u64()
        .unwrap_or(0)
        < 1
    {
        assert!(Instant::now() < until, "{:?}", f.operator("/api/v2/jobs/1"));
        std::thread::sleep(Duration::from_millis(20));
    }
    // The cause is recorded for the dashboard: the foreign folder is in the way.
    let problem = f.operator("/api/v2/jobs/1").1["details"]["last_problem"].clone();
    assert_eq!(problem["stage"], "delivery", "{problem}");
    assert_eq!(
        problem["operation"], "staging_directory_create",
        "{problem}"
    );
    assert_eq!(problem["errno"], 17, "{problem}");
    assert!(
        problem["diagnostic"]
            .as_str()
            .unwrap()
            .starts_with("staging_directory_create errno=17")
    );
    f.stop();
    {
        // Reach review without waiting for backoff, then remove only this
        // test's foreign collision so the reviewed retry can succeed.
        let s = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
        // First recording-root mkdir definitely returned EEXIST: no pending
        // allocation remains and the foreign bytes are still untouched.
        assert_eq!(fs::read(collision.join("a")).unwrap(), b"foreign");
        assert!(!collision.join(".staging").exists());
        while s.status(1).unwrap().unwrap().delivery.unwrap().0 < 3 {
            s.delivery_failed(1, 100).unwrap();
        }
    }
    fs::remove_file(collision.join("a")).unwrap();
    fs::remove_dir(&collision).unwrap();
    f.start();

    let ok = a.login("admin", PASSWORD);
    let cookie = ok.cookie();
    let csrf = ok.header("mover-csrf-token").unwrap().to_owned();
    let page = a.session_path("/api/v2/admin/jobs", &cookie, "").json();
    let review = page["items"][0]["retry_review"].clone();
    assert_eq!(review["job_id"], "1");
    assert_eq!(review["review_epoch"], 0);
    let instance = review["instance_id"].as_str().unwrap().to_owned();
    let body = br#"{"job_ids":[1]}"#;
    let header = retry_header(&instance, &[1], &[Some(0)], "Removed the \"foreign\" file");
    let post =
        |headers: &str, body: &[u8]| a.call("POST", "/api/v2/admin/jobs/retry", headers, body);
    let full = |context: &str| {
        format!(
            "Cookie: {cookie}\r\nOrigin: {}\r\nMover-CSRF-Token: {csrf}\r\nContent-Type: application/json\r\nMover-Retry-Context: {context}\r\n",
            a.origin()
        )
    };

    // Precedence: method, authentication, Origin/CSRF, media type, then context.
    let r = a.call(
        "GET",
        "/api/v2/admin/jobs/retry",
        &format!("Cookie: {cookie}\r\n"),
        &[],
    );
    assert_eq!((r.status, r.header("allow")), (405, Some("POST")));
    assert_eq!(
        post(
            &format!(
                "Origin: {}\r\nContent-Type: application/json\r\nMover-Retry-Context: {header}\r\n",
                a.origin()
            ),
            body
        )
        .status,
        401
    );
    let no_origin = format!(
        "Cookie: {cookie}\r\nMover-CSRF-Token: {csrf}\r\nContent-Type: application/json\r\nMover-Retry-Context: {header}\r\n"
    );
    assert_eq!(post(&no_origin, body).status, 403);
    let no_csrf = format!(
        "Cookie: {cookie}\r\nOrigin: {}\r\nContent-Type: application/json\r\nMover-Retry-Context: {header}\r\n",
        a.origin()
    );
    assert_eq!(post(&no_csrf, body).status, 403);
    let wrong_csrf = full(&header).replace(&csrf, &"0".repeat(csrf.len()));
    assert_eq!(post(&wrong_csrf, body).status, 403);
    let text = full(&header).replace("application/json", "text/plain");
    assert_eq!(
        post(&text, body).json(),
        json!({"error":"unsupported_media_type"})
    );
    let missing = full(&header).replace(&format!("Mover-Retry-Context: {header}\r\n"), "");
    assert_eq!(
        post(&missing, body).json(),
        json!({"error":"invalid_retry_context"})
    );
    assert_eq!(
        post(&full(&header), br#"{"job_ids":[1,1]}"#).json(),
        json!({"error":"invalid_retry_context"})
    );
    assert_eq!(
        post(&full(&header), br#"{"job_ids":[]}"#).json(),
        json!({"error":"invalid_selection"})
    );
    let foreign = retry_header(&"0".repeat(32), &[1], &[Some(0)], "x");
    let r = post(&full(&foreign), body);
    assert_eq!(
        (r.status, r.json()),
        (409, json!({"error":"review_conflict"}))
    );
    // A non-null epoch for a never-allocated job ID refuses the whole request.
    let future = retry_header(&instance, &[1, 99], &[Some(0), Some(0)], "x");
    let r = post(&full(&future), br#"{"job_ids":[1,99]}"#);
    assert_eq!(
        (r.status, r.json()),
        (400, json!({"error":"invalid_retry_context"}))
    );
    let r = post(&full(&format!("v1.{}", "A".repeat(6142))), body);
    assert_eq!(r.status, 431);
    // None of the refusals scheduled anything.
    assert_eq!(
        f.operator("/api/v2/jobs/1").1["details"]["condition"],
        "ReviewRequired"
    );

    // Accepted, then an exact resend replays the stored outcome.
    let r = post(&full(&header), body);
    assert_eq!(r.status, 202, "{}", String::from_utf8_lossy(&r.body));
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let accepted = json!({"accepted_count":1,"failed_count":0,"skipped_count":0});
    assert_eq!(r.json(), accepted);
    assert_eq!(post(&full(&header), body).json(), accepted);
    wait_commit(&f);
    assert_eq!(fs::read(collision.join("a")).unwrap(), b"alpha");
    // Still the original outcome after delivery committed.
    assert_eq!(post(&full(&header), body).json(), accepted);
    // A new context for the delivered job skips; a null epoch also skips.
    let later = retry_header(&instance, &[1], &[Some(0)], "Second look");
    assert_eq!(
        post(&full(&later), body).json(),
        json!({"accepted_count":0,"failed_count":0,"skipped_count":1})
    );
    let null = retry_header(&instance, &[1], &[None], "Second look");
    assert_eq!(
        post(&full(&null), body).json(),
        json!({"accepted_count":0,"failed_count":0,"skipped_count":1})
    );
    // The audit names the account principal and the exact reason.
    let detail = f.operator("/api/v2/jobs/1").1;
    let resume = &detail["details"]["latest_resume"];
    assert_eq!(resume["reason"], "Removed the \"foreign\" file");
    assert_eq!(resume["actor"].as_str().unwrap().len(), 64);
    // After delivery the recorded problem remains as history.
    assert_eq!(detail["details"]["last_problem"]["errno"], 17);
    // After sign-out the same request discloses nothing.
    assert_eq!(
        a.logout(
            &cookie,
            &format!("Origin: {}\r\nMover-CSRF-Token: {csrf}\r\n", a.origin())
        )
        .status,
        204
    );
    assert_eq!(post(&full(&header), body).status, 401);
    f.stop();
}

#[test]
fn admin_cancel_needs_a_matching_confirmation_and_stops_the_job() {
    let _suite = crate::test_support::enter();
    let (mut f, a) = admin_fixture();
    // A job waiting for its second file (not yet handed off).
    fs::write(f.root.join("source/current/a"), b"alpha").unwrap();
    let (code, waiting) = f.https("POST", "/api/v2/jobs", "", &f.input());
    assert_eq!(
        (code, waiting["error"].as_str()),
        (409, Some("source_file_missing"))
    );
    let ok = a.login("admin", PASSWORD);
    let cookie = ok.cookie();
    let csrf = ok.header("mover-csrf-token").unwrap().to_owned();
    let get = |query: &str| {
        a.session_path(
            &format!("/api/v2/admin/jobs?{query}"),
            &cookie,
            &format!(
                "Mover-Admin-Activity: interaction\r\nOrigin: {}\r\nMover-CSRF-Token: {csrf}\r\n",
                a.origin()
            ),
        )
    };
    // Confirmation mode: strict query.
    assert_eq!(
        a.call(
            "GET",
            "/api/v2/admin/jobs?confirm_action=cancel&job_ids=1",
            "",
            &[]
        )
        .status,
        401
    );
    for bad in [
        "confirm_action=cancel",
        "job_ids=1",
        "confirm_action=cancel&job_ids=0",
        "confirm_action=cancel&job_ids=01",
        "confirm_action=cancel&job_ids=1,",
        "confirm_action=cancel&job_ids=1&job_ids=1",
        "confirm_action=cancel&job_ids=1&limit=5",
        "confirm_action=delete-data&job_ids=1",
    ] {
        let r = get(bad);
        assert_eq!(
            (r.status, r.json()),
            (400, json!({"error":"invalid_selection"})),
            "{bad}"
        );
    }
    let preview = get("confirm_action=cancel&job_ids=1");
    assert_eq!(preview.status, 200);
    assert_eq!(preview.header("cache-control"), Some("no-store"));
    let body = preview.json();
    assert_eq!(body["items"], json!([]));
    assert_eq!(body["next_cursor"], Value::Null);
    let c = &body["confirmation"];
    assert_eq!(c["action"], "cancel");
    assert_eq!(c["job_ids"], json!([1]));
    assert_eq!(c["complete"], true);
    assert_eq!(c["deletion_targets"], json!([]));
    let proof = c["token"].as_str().unwrap().to_owned();
    assert!(proof.starts_with("c1."));
    let other = get("confirm_action=cancel&job_ids=1,1").json()["confirmation"]["token"]
        .as_str()
        .unwrap()
        .to_owned();
    // A proof issued before job 2 exists can never cancel job 2.
    let future = get("confirm_action=cancel&job_ids=2").json()["confirmation"]["token"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(future.contains(".1."), "high-water 1 bound: {future}");

    let headers = |proof: Option<&str>| {
        format!(
            "Cookie: {cookie}\r\nOrigin: {}\r\nMover-CSRF-Token: {csrf}\r\nContent-Type: application/json\r\n{}",
            a.origin(),
            proof.map_or(String::new(), |p| format!("Mover-Confirmation: {p}\r\n"))
        )
    };
    let post =
        |headers: &str, body: &[u8]| a.call("POST", "/api/v2/admin/jobs/cancel", headers, body);
    let one = br#"{"job_ids":[1]}"#;
    let r = a.call(
        "GET",
        "/api/v2/admin/jobs/cancel",
        &format!("Cookie: {cookie}\r\n"),
        &[],
    );
    assert_eq!((r.status, r.header("allow")), (405, Some("POST")));
    assert_eq!(
        post(
            &headers(Some(&proof)).replace(&format!("Cookie: {cookie}\r\n"), ""),
            one
        )
        .status,
        401
    );
    assert_eq!(
        post(
            &headers(Some(&proof)).replace(&a.origin(), "https://evil.example"),
            one
        )
        .status,
        403
    );
    assert_eq!(
        post(
            &headers(Some(&proof)).replace("application/json", "text/plain"),
            one
        )
        .status,
        415
    );
    let invalid = json!({"error":"invalid_confirmation"});
    assert_eq!(post(&headers(None), one).json(), invalid);
    // A proof for another selection (here [1,1]) cannot cancel [1], and vice versa.
    assert_eq!(post(&headers(Some(&other)), one).json(), invalid);
    assert_eq!(
        post(&headers(Some(&proof)), br#"{"job_ids":[1,1]}"#).json(),
        invalid
    );
    assert_eq!(
        post(&headers(Some(&format!("{proof}0"))), one).json(),
        invalid
    );
    assert_eq!(
        post(&headers(Some(&proof)), br#"{"job_ids":[]}"#).json(),
        json!({"error":"invalid_selection"})
    );
    assert_eq!(
        f.operator("/api/v2/jobs/1").1["details"]["condition"],
        "AwaitingClaims"
    );
    let future_headers = format!(
        "Cookie: {cookie}\r\nOrigin: {}\r\nMover-CSRF-Token: {csrf}\r\nContent-Type: application/json\r\nMover-Confirmation: {future}\r\n",
        a.origin()
    );
    let skip = json!({"accepted_count":0,"failed_count":0,"skipped_count":1});
    assert_eq!(post(&future_headers, br#"{"job_ids":[2]}"#).json(), skip);
    // Job 2 is created afterwards (waiting for a file); the same still-valid
    // proof skips it.
    let mut second = f.input();
    second["recording_id"] = json!("0b6f1c2c-1e9d-4b8a-a7f1-2b5d3c4e5f61");
    fs::write(f.root.join("source/current/c"), b"charlie").unwrap();
    second["files"] = json!(["c", "never-there"]);
    second
        .as_object_mut()
        .unwrap()
        .remove("expected_sizes_bytes");
    let (code, created) = f.https("POST", "/api/v2/jobs", "", &second);
    assert_eq!(
        (code, created["error"].as_str()),
        (409, Some("source_file_missing"))
    );
    assert_eq!(f.operator("/api/v2/jobs/2").0, 200, "job 2 now exists");
    assert_eq!(post(&future_headers, br#"{"job_ids":[2]}"#).json(), skip);
    assert_eq!(
        f.operator("/api/v2/jobs/2").1["details"]["condition"],
        "AwaitingClaims"
    );

    // Accepted; a lost-reply resend of the same request cannot cancel twice.
    let r = post(&headers(Some(&proof)), one);
    assert_eq!(r.status, 202, "{}", String::from_utf8_lossy(&r.body));
    assert_eq!(
        r.json(),
        json!({"accepted_count":1,"failed_count":0,"skipped_count":0})
    );
    let again = post(&headers(Some(&proof)), one).json();
    assert_eq!(again["accepted_count"], 0, "{again}");
    let until = Instant::now() + Duration::from_secs(10);
    while f.operator("/api/v2/jobs/1").1["details"]["condition"] != "Cancelled" {
        assert!(Instant::now() < until, "{:?}", f.operator("/api/v2/jobs/1"));
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        post(&headers(Some(&proof)), one).json(),
        json!({"accepted_count":0,"failed_count":0,"skipped_count":1})
    );
    let detail = f.operator("/api/v2/jobs/1").1;
    assert_eq!(detail["details"]["cancellation"]["state"], "Cancelled");
    let row = &a.session_path("/api/v2/admin/jobs", &cookie, "").json()["items"][0];
    assert_eq!(row["condition"], "Cancelled");
    assert_eq!(row["cancellation"]["state"], "Cancelled");
    // The sender's resubmission honors the cancellation; the file stays.
    fs::create_dir_all(f.root.join("source/current/sub")).unwrap();
    fs::write(f.root.join("source/current/sub/b"), b"bravo!!").unwrap();
    let (code, refused) = f.https("POST", "/api/v2/jobs", "", &f.input());
    assert_eq!(
        (code, refused["error"].as_str()),
        (409, Some("recording_cancelled"))
    );
    assert!(f.root.join("source/current/sub/b").exists());
    // Sign-out voids the proof even for a new session of the same account.
    assert_eq!(
        a.logout(
            &cookie,
            &format!("Origin: {}\r\nMover-CSRF-Token: {csrf}\r\n", a.origin())
        )
        .status,
        204
    );
    let ok = a.login("admin", PASSWORD);
    let (cookie2, csrf2) = (
        ok.cookie(),
        ok.header("mover-csrf-token").unwrap().to_owned(),
    );
    let fresh = format!(
        "Cookie: {cookie2}\r\nOrigin: {}\r\nMover-CSRF-Token: {csrf2}\r\nContent-Type: application/json\r\nMover-Confirmation: {proof}\r\n",
        a.origin()
    );
    assert_eq!(post(&fresh, one).json(), invalid);
    f.stop();
}

#[test]
fn admin_clear_history_forgets_delivered_and_cancelled_jobs_but_keeps_files() {
    let _suite = crate::test_support::enter();
    let (mut f, a) = admin_fixture();
    prepare_payload(&f);
    assert_eq!(f.https("POST", "/api/v2/jobs", "", &f.input()).0, 202);
    wait_commit(&f);
    // Job 2 waits for a file, then gets cancelled.
    fs::write(f.root.join("source/current/c"), b"charlie").unwrap();
    let mut second = f.input();
    second["recording_id"] = json!("0b6f1c2c-1e9d-4b8a-a7f1-2b5d3c4e5f62");
    second["files"] = json!(["c", "never-there"]);
    second
        .as_object_mut()
        .unwrap()
        .remove("expected_sizes_bytes");
    assert_eq!(
        f.https("POST", "/api/v2/jobs", "", &second).1["error"],
        "source_file_missing"
    );
    let ok = a.login("admin", PASSWORD);
    let cookie = ok.cookie();
    let csrf = ok.header("mover-csrf-token").unwrap().to_owned();
    let proof = |action: &str, ids: &str| {
        a.session_path(
            &format!("/api/v2/admin/jobs?confirm_action={action}&job_ids={ids}"),
            &cookie,
            &format!(
                "Mover-Admin-Activity: interaction\r\nOrigin: {}\r\nMover-CSRF-Token: {csrf}\r\n",
                a.origin()
            ),
        )
        .json()["confirmation"]["token"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let send = |route: &str, proof: &str, body: &[u8]| {
        a.call(
            "POST",
            route,
            &format!(
                "Cookie: {cookie}\r\nOrigin: {}\r\nMover-CSRF-Token: {csrf}\r\nContent-Type: application/json\r\nMover-Confirmation: {proof}\r\n",
                a.origin()
            ),
            body,
        )
    };
    let clear = "/api/v2/admin/jobs/clear-history";
    // Precedence and proof binding: a cancel proof cannot clear.
    let r = a.call("GET", clear, &format!("Cookie: {cookie}\r\n"), &[]);
    assert_eq!((r.status, r.header("allow")), (405, Some("POST")));
    let wrong = proof("cancel", "1");
    assert_eq!(
        send(clear, &wrong, br#"{"job_ids":[1]}"#).json(),
        json!({"error":"invalid_confirmation"})
    );
    // Unfinished job 2 is not eligible yet: nothing removed.
    let p2 = proof("clear-history", "2");
    let r = send(clear, &p2, br#"{"job_ids":[2]}"#);
    assert_eq!((r.status, r.json()), (200, json!({"cleared_count":0})));
    // Delivered job 1 is forgotten; its delivered files stay.
    let p1 = proof("clear-history", "1");
    let r = send(clear, &p1, br#"{"job_ids":[1]}"#);
    assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
    assert_eq!(r.header("cache-control"), Some("no-store"));
    assert_eq!(r.json(), json!({"cleared_count":1}));
    assert_eq!(f.operator("/api/v2/jobs/1").0, 404);
    assert_eq!(a.session_path("/api/v2/jobs/1", &cookie, "").status, 404);
    assert!(
        f.root
            .join(format!("destination/{UUID}/COMMITTED.json"))
            .exists()
    );
    assert_eq!(
        fs::read(f.root.join(format!("destination/{UUID}/a"))).unwrap(),
        b"alpha"
    );
    // A resend removes nothing more.
    assert_eq!(
        send(clear, &p1, br#"{"job_ids":[1]}"#).json(),
        json!({"cleared_count":0})
    );
    // Cancel job 2, wait for the confirmed stop, then clear it.
    let pc = proof("cancel", "2");
    assert_eq!(
        send("/api/v2/admin/jobs/cancel", &pc, br#"{"job_ids":[2]}"#).json()["accepted_count"],
        1
    );
    let until = Instant::now() + Duration::from_secs(10);
    while f.operator("/api/v2/jobs/2").1["details"]["condition"] != "Cancelled" {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(20));
    }
    let p2 = proof("clear-history", "2");
    assert_eq!(
        send(clear, &p2, br#"{"job_ids":[2]}"#).json(),
        json!({"cleared_count":1})
    );
    assert_eq!(f.operator("/api/v2/jobs/2").0, 404);
    // The file the mover had taken over stays on disk, no longer tracked.
    assert_eq!(
        fs::read(f.root.join("source/.file-mover/2-0/data")).unwrap(),
        b"charlie"
    );
    let page = a.session_path("/api/v2/admin/jobs", &cookie, "").json();
    assert_eq!(page["items"], json!([]));
    f.stop();
}

#[test]
fn admin_delete_data_is_off_by_default_and_removes_only_retained_copies() {
    let _suite = crate::test_support::enter();
    let (mut f, a) = admin_fixture();
    prepare_payload(&f);
    assert_eq!(f.https("POST", "/api/v2/jobs", "", &f.input()).0, 202);
    wait_commit(&f);
    let session = |a: &Admin| {
        let ok = a.login("admin", PASSWORD);
        (
            ok.cookie(),
            ok.header("mover-csrf-token").unwrap().to_owned(),
        )
    };
    let preview = |a: &Admin, cookie: &str, csrf: &str, action: &str, ids: &str| {
        a.session_path(
            &format!("/api/v2/admin/jobs?confirm_action={action}&job_ids={ids}"),
            cookie,
            &format!(
                "Mover-Admin-Activity: interaction\r\nOrigin: {}\r\nMover-CSRF-Token: {csrf}\r\n",
                a.origin()
            ),
        )
    };
    let send = |a: &Admin, cookie: &str, csrf: &str, route: &str, proof: &str, body: &[u8]| {
        a.call(
            "POST",
            route,
            &format!(
                "Cookie: {cookie}\r\nOrigin: {}\r\nMover-CSRF-Token: {csrf}\r\nContent-Type: application/json\r\nMover-Confirmation: {proof}\r\n",
                a.origin()
            ),
            body,
        )
    };
    let delete = "/api/v2/admin/jobs/delete-data";
    // Off by default: no preview, the route does not exist, the UI is told.
    let (cookie, csrf) = session(&a);
    assert_eq!(
        a.session(&cookie, "").json()["data_deletion_enabled"],
        false
    );
    assert_eq!(
        preview(&a, &cookie, &csrf, "delete-data", "1").json(),
        json!({"error":"invalid_selection"})
    );
    let r = send(
        &a,
        &cookie,
        &csrf,
        delete,
        "c1.1.1.-.00",
        br#"{"job_ids":[1]}"#,
    );
    assert_eq!((r.status, r.json()), (404, json!({"error":"not_found"})));
    // The partial-destination action is off with it.
    let partial = "/api/v2/admin/jobs/delete-destination-data";
    assert_eq!(
        preview(&a, &cookie, &csrf, "delete-destination-data", "1").json(),
        json!({"error":"invalid_selection"})
    );
    let r = send(
        &a,
        &cookie,
        &csrf,
        partial,
        "c1.1.1.-.00",
        br#"{"job_ids":[1]}"#,
    );
    assert_eq!((r.status, r.json()), (404, json!({"error":"not_found"})));
    // Enable it for this host.
    f.stop();
    f.config["admin_ingress"]["allow_data_deletion"] = json!(true);
    f.save();
    f.start();
    let (cookie, csrf) = session(&a);
    assert_eq!(a.session(&cookie, "").json()["data_deletion_enabled"], true);
    assert_eq!(
        preview(&a, &cookie, &csrf, "delete-data", "1,1").json(),
        json!({"error":"invalid_selection"})
    );
    let c = preview(&a, &cookie, &csrf, "delete-data", "1").json()["confirmation"].clone();
    let targets = c["deletion_targets"].as_array().unwrap();
    assert_eq!(targets.len(), 2, "{c}");
    assert_eq!(
        targets[0],
        json!({"job_id":"1","file_id":"0","kind":"RetainedSource","relative_path":"a","attempt":null,"size_bytes":5})
    );
    assert_eq!(targets[1]["relative_path"], "sub/b");
    let proof = c["token"].as_str().unwrap().to_owned();
    // A cancel proof cannot delete.
    let wrong = preview(&a, &cookie, &csrf, "cancel", "1").json()["confirmation"]["token"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        send(&a, &cookie, &csrf, delete, &wrong, br#"{"job_ids":[1]}"#).json(),
        json!({"error":"invalid_confirmation"})
    );
    // The partial-destination action is separate: a delivered job has nothing
    // to offer there, and neither action's proof works for the other.
    let other =
        preview(&a, &cookie, &csrf, "delete-destination-data", "1").json()["confirmation"].clone();
    assert_eq!(other["action"], "delete-destination-data");
    assert_eq!(other["deletion_targets"], json!([]));
    let other = other["token"].as_str().unwrap().to_owned();
    assert_eq!(
        send(&a, &cookie, &csrf, delete, &other, br#"{"job_ids":[1]}"#).json(),
        json!({"error":"invalid_confirmation"})
    );
    assert_eq!(
        send(&a, &cookie, &csrf, partial, &proof, br#"{"job_ids":[1]}"#).json(),
        json!({"error":"invalid_confirmation"})
    );
    assert_eq!(
        send(&a, &cookie, &csrf, partial, &other, br#"{"job_ids":[1]}"#).json(),
        json!({"deleted_count":0,"failed_count":0,"completion_pending":false})
    );
    let action_started = Instant::now();
    let r = send(&a, &cookie, &csrf, delete, &proof, br#"{"job_ids":[1]}"#);
    if r.status != 202 {
        // Never retry an uncertain mutation: its writer command may still
        // complete after the public two-second reply deadline.
        eprintln!(
            "ADMIN_DELETE_FAILURE elapsed={:?} status={} body={} service_stderr={}",
            action_started.elapsed(),
            r.status,
            String::from_utf8_lossy(&r.body),
            fs::read_to_string(f.root.join("service.log")).unwrap()
        );
        eprintln!(
            "ADMIN_DELETE_FAILURE job=1 status={:?}",
            f.operator("/api/v2/jobs/1")
        );
    }
    assert_eq!(r.status, 202, "{}", String::from_utf8_lossy(&r.body));
    let until = Instant::now() + Duration::from_secs(10);
    while f.operator("/api/v2/jobs/1").1["details"]["deletion"]["completion_pending"] != false {
        assert!(Instant::now() < until, "{:?}", f.operator("/api/v2/jobs/1"));
        std::thread::sleep(Duration::from_millis(20));
    }
    let done = json!({"completion_pending":false,"deleted_count":2,"failed_count":0});
    assert_eq!(f.operator("/api/v2/jobs/1").1["details"]["deletion"], done);
    assert!(!f.root.join("source/.file-mover/1-0").exists());
    assert!(!f.root.join("source/.file-mover/1-1").exists());
    assert_eq!(
        fs::read(f.root.join(format!("destination/{UUID}/a"))).unwrap(),
        b"alpha"
    );
    assert!(
        f.root
            .join(format!("destination/{UUID}/COMMITTED.json"))
            .exists()
    );
    // The same confirmation replays that pass; a fresh one finds nothing to do.
    assert_eq!(
        send(&a, &cookie, &csrf, delete, &proof, br#"{"job_ids":[1]}"#).json(),
        done
    );
    let fresh = preview(&a, &cookie, &csrf, "delete-data", "1").json()["confirmation"].clone();
    assert_eq!(fresh["deletion_targets"], json!([]));
    assert_eq!(
        send(
            &a,
            &cookie,
            &csrf,
            delete,
            fresh["token"].as_str().unwrap(),
            br#"{"job_ids":[1]}"#
        )
        .json(),
        json!({"deleted_count":0,"failed_count":0,"completion_pending":false})
    );
    // Cancelled job 2: an older confirmation is stale once a newer pass ran.
    fs::write(f.root.join("source/current/c"), b"charlie").unwrap();
    let mut second = f.input();
    second["recording_id"] = json!("0b6f1c2c-1e9d-4b8a-a7f1-2b5d3c4e5f63");
    second["files"] = json!(["c", "never-there"]);
    second
        .as_object_mut()
        .unwrap()
        .remove("expected_sizes_bytes");
    assert_eq!(
        f.https("POST", "/api/v2/jobs", "", &second).1["error"],
        "source_file_missing"
    );
    let pc = preview(&a, &cookie, &csrf, "cancel", "2").json()["confirmation"]["token"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        send(
            &a,
            &cookie,
            &csrf,
            "/api/v2/admin/jobs/cancel",
            &pc,
            br#"{"job_ids":[2]}"#
        )
        .json()["accepted_count"],
        1
    );
    let until = Instant::now() + Duration::from_secs(10);
    while f.operator("/api/v2/jobs/2").1["details"]["condition"] != "Cancelled" {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(20));
    }
    let older = preview(&a, &cookie, &csrf, "delete-data", "2").json()["confirmation"]["token"]
        .as_str()
        .unwrap()
        .to_owned();
    // Issued a second later, so it is a distinct confirmation (identical scope
    // and expiry would make the same proof, which correctly replays).
    std::thread::sleep(Duration::from_millis(1100));
    let newer = preview(&a, &cookie, &csrf, "delete-data", "2").json()["confirmation"]["token"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        send(&a, &cookie, &csrf, delete, &newer, br#"{"job_ids":[2]}"#).status,
        202
    );
    let until = Instant::now() + Duration::from_secs(10);
    while f.operator("/api/v2/jobs/2").1["details"]["deletion"]["completion_pending"] != false {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!f.root.join("source/.file-mover/2-0").exists());
    let r = send(&a, &cookie, &csrf, delete, &older, br#"{"job_ids":[2]}"#);
    assert_eq!(
        (r.status, r.json()),
        (409, json!({"error":"stale_confirmation"}))
    );
    // Once the pass is done, the job can be cleared.
    let p1 = preview(&a, &cookie, &csrf, "clear-history", "1").json()["confirmation"]["token"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        send(
            &a,
            &cookie,
            &csrf,
            "/api/v2/admin/jobs/clear-history",
            &p1,
            br#"{"job_ids":[1]}"#
        )
        .json(),
        json!({"cleared_count":1})
    );
    f.stop();
}

/// Host-local account command against the running service (live path).
fn account_command(
    f: &Fixture,
    action: &str,
    extra: &[&str],
    input: Option<Value>,
) -> std::process::Output {
    let mut c = f.command();
    c.arg(action)
        .arg(f.root.join("config.json"))
        .arg("--account-dir")
        .arg(f.root.join("accounts"))
        .args(extra)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    if input.is_some() {
        c.arg("--stdin");
    }
    let mut child = c.spawn().unwrap();
    if let Some(input) = input {
        child
            .stdin
            .take()
            .unwrap()
            .write_all(&serde_json::to_vec(&input).unwrap())
            .unwrap();
    } else {
        drop(child.stdin.take());
    }
    child.wait_with_output().unwrap()
}

/// One raw request on the account socket; None when closed without a reply.
fn account_socket(socket: &std::path::Path, request: &[u8]) -> Option<Value> {
    let mut stream = std::os::unix::net::UnixStream::connect(socket).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    let _ = stream.write_all(request);
    let _ = stream.shutdown(std::net::Shutdown::Write);
    let mut out = Vec::new();
    let _ = stream.read_to_end(&mut out);
    (!out.is_empty()).then(|| serde_json::from_slice(&out).unwrap())
}

#[test]
fn live_password_change_activates_without_restart() {
    let _suite = crate::test_support::enter();
    // Without the dashboard there is no account control endpoint.
    let mut plain = Fixture::new(true);
    plain.initialize();
    plain.start();
    assert!(!plain.root.join("state/account.sock").exists());
    plain.stop();

    let (mut f, a) = admin_fixture();
    let socket = f.root.join("state/account.sock");
    let meta = fs::symlink_metadata(&socket).unwrap();
    assert!(std::os::unix::fs::FileTypeExt::is_socket(&meta.file_type()));
    assert_eq!(meta.permissions().mode() & 0o7777, 0o600);
    let first = a.login("admin", PASSWORD);
    assert_eq!(first.status, 200);
    let cookie = first.cookie();

    let status = account_command(&f, "--admin-account-status", &[], None);
    assert!(status.status.success(), "{status:?}");
    let s: Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(s["active_revision"], "1");
    assert_eq!(s["published_revision"], "1");
    assert_eq!(s["username"], "admin");
    assert!(s.get("verifier").is_none());
    let instance = s["instance_id"].as_str().unwrap().to_owned();

    // Live change through the CLI: published and active before it returns.
    const NEW: &str = "disposable replacement";
    let out = account_command(
        &f,
        "--admin-password-change",
        &[],
        Some(json!({"password":NEW,"confirm_password":NEW})),
    );
    assert!(out.status.success(), "{out:?}");
    let printed = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(!printed.contains("argon2") && !printed.contains(NEW));
    let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(reply["outcome"], "activated");
    assert_eq!(reply["revision"], "2");
    assert_eq!(reply["settled"], true);
    let change = reply["change_id"].as_str().unwrap().to_owned();
    // The change id is shown before sending, so an interrupt can still look it up.
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .contains(&format!("Submitting password change {change}")),
        "{out:?}"
    );
    assert_eq!(a.session(&cookie, "").status, 401, "old session ends");
    assert_eq!(
        a.login("admin", PASSWORD).status,
        401,
        "old password refused"
    );
    assert_eq!(a.login("admin", NEW).status, 200);
    let record: Value =
        serde_json::from_slice(&fs::read(f.root.join("accounts/admin-account.json")).unwrap())
            .unwrap();
    assert_eq!(record["revision"], 2);
    let looked = account_command(
        &f,
        "--admin-account-status",
        &["--change-id", &change],
        None,
    );
    assert!(looked.status.success(), "{looked:?}");
    let looked: Value = serde_json::from_slice(&looked.stdout).unwrap();
    assert_eq!(looked["change"]["outcome"], "activated");
    assert_eq!(looked["change"]["standing"], "active");

    // Refusals on the socket itself: nothing changes.
    let other = file_mover::password::Verifier::create(
        &file_mover::password::Password::new(b"disposable third".to_vec()).unwrap(),
    )
    .unwrap();
    let replace = |instance: &str, id: &str, base: &str, verifier: &str| {
        serde_json::to_vec(
            &json!({"version":1,"command":"password-replace","instance_id":instance,
            "change_id":id,"base_revision":base,"verifier":verifier}),
        )
        .unwrap()
    };
    let (x, y, z) = ("ab".repeat(32), "cd".repeat(32), "ef".repeat(32));
    let code = |r: Option<Value>| r.unwrap()["code"].as_str().unwrap().to_owned();
    assert_eq!(
        code(account_socket(
            &socket,
            &replace(&instance, &x, "1", other.encoded())
        )),
        "revision_conflict"
    );
    assert_eq!(
        code(account_socket(
            &socket,
            &replace(&instance, &x, "2", other.encoded())
        )),
        "duplicate_change"
    );
    assert_eq!(
        code(account_socket(
            &socket,
            &replace("other", &y, "2", other.encoded())
        )),
        "instance_changed"
    );
    assert_eq!(
        code(account_socket(
            &socket,
            &replace(&instance, &y, "2", "$argon2id$v=19$m=8,t=1,p=1$AAAA$AAAA")
        )),
        "invalid_verifier"
    );
    assert!(
        account_socket(&socket, &vec![b' '; 4096]).is_none(),
        "oversize closes"
    );
    assert!(
        account_socket(
            &socket,
            br#"{"version":1,"command":"account-status","extra":1}"#
        )
        .is_none(),
        "unknown keys close"
    );
    // Refusals changed nothing (logins are rate limited: five per minute).
    let same = account_command(&f, "--admin-account-status", &[], None);
    let same: Value = serde_json::from_slice(&same.stdout).unwrap();
    assert_eq!(same["active_revision"], "2");
    assert_eq!(same["published_revision"], "2");

    // A later change supersedes the first.
    let third = account_socket(&socket, &replace(&instance, &z, "2", other.encoded())).unwrap();
    assert_eq!(third["outcome"], "activated");
    assert_eq!(third["revision"], "3");
    let status = |id: &str| {
        account_socket(
            &socket,
            &serde_json::to_vec(&json!({"version":1,"command":"account-status","instance_id":instance,"change_id":id}))
                .unwrap(),
        )
        .unwrap()
    };
    assert_eq!(status(&change)["change"]["standing"], "superseded");
    assert_eq!(status(&z)["change"]["standing"], "active");
    assert_eq!(status(&x)["change"]["outcome"], "unchanged");
    assert_eq!(a.login("admin", "disposable third").status, 200);

    // Restart loads the published record; retained history is gone. The
    // exact earlier request is refused by the new process identity, and even
    // re-aimed at the new instance by its base revision.
    f.stop();
    assert!(!socket.exists());
    f.start();
    assert_eq!(a.login("admin", NEW).status, 401);
    assert_eq!(a.login("admin", "disposable third").status, 200);
    assert_eq!(
        code(account_socket(
            &socket,
            &replace(&instance, &z, "2", other.encoded())
        )),
        "instance_changed"
    );
    let restarted = account_command(&f, "--admin-account-status", &["--change-id", &z], None);
    let restarted: Value = serde_json::from_slice(&restarted.stdout).unwrap();
    assert!(restarted["change"].is_null(), "history is not retained");
    assert_eq!(restarted["active_revision"], "3");
    let instance = restarted["instance_id"].as_str().unwrap();
    assert_ne!(instance, s["instance_id"]);
    assert_eq!(
        code(account_socket(
            &socket,
            &replace(instance, &z, "2", other.encoded())
        )),
        "revision_conflict"
    );
    let log = fs::read_to_string(f.root.join("service.log")).unwrap();
    for secret in [PASSWORD, NEW, "disposable third", other.encoded()] {
        assert!(!log.contains(secret));
    }
    f.stop();
}

#[test]
fn admin_file_name_search_matches_nested_paths_in_bounded_chunks() {
    let _suite = crate::test_support::enter();
    let (mut f, a) = admin_fixture();
    // Job 1 through the producer route: its files have not arrived, so it is
    // recorded with its names and waits.
    let input = json!({"recording_id":UUID,"generator_id":"recorder",
        "source_directory":f.root.join("source/current"),
        "files":["deep/Run-7/f0","Needle-Old.bin"]});
    assert_eq!(
        f.https("POST", "/api/v2/jobs", "", &input).1["error"],
        "source_file_missing"
    );
    // Jobs 2-34 seeded offline with the same context: 32 jobs of 256 names,
    // then one with a nested name and a mixed-case one (8,196 rows in all).
    f.stop();
    {
        let s = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
        let context = s.get(1).unwrap().unwrap().context;
        let source = f.root.join("source/current");
        for n in 2..=34 {
            let names: Vec<String> = if n == 34 {
                vec!["deep/Run-7/take.wav".into(), "Sub/B".into()]
            } else {
                (0..256).map(|i| format!("j{n}/file-{i}.bin")).collect()
            };
            let id = mover_core::RecordingId::parse(&format!("00000000-0000-4000-8000-{n:012}"))
                .unwrap();
            let request = mover_core::ProducerRequest::new(
                "recorder".into(),
                id,
                source.to_str().unwrap().into(),
                names,
                None,
            )
            .unwrap();
            let submission = mover_core::Submission::from_producer(request);
            assert_eq!(s.accept(&submission, &context).unwrap().job_id, n);
        }
    }
    f.start();

    let path = |q: &str| format!("/api/v2/admin/jobs/search?{q}");
    assert_eq!(a.call("GET", &path("q=x"), "", &[]).status, 401);
    let ok = a.login("admin", PASSWORD);
    let cookie = ok.cookie();
    let csrf = ok.header("mover-csrf-token").unwrap().to_owned();
    let get = |q: &str| a.session_path(&path(q), &cookie, "");
    let search = |q: &str| {
        let r = get(q);
        assert_eq!(r.status, 200, "{q}: {}", r.json());
        assert_eq!(r.header("cache-control"), Some("no-store"));
        r.json()
    };
    // The first chunk ends after job 2 (the job boundary past 8,192 rows);
    // the cursor continues with job 1.
    let first = search("q=run-7");
    assert_eq!(first["job_ids"], json!(["34"]));
    assert_eq!(first["scanned_jobs"], 33);
    let cursor = first["next_cursor"].as_str().unwrap().to_owned();
    let second = search(&format!("q=run-7&cursor={cursor}"));
    assert_eq!(
        second,
        json!({"job_ids":["1"],"next_cursor":null,"scanned_jobs":1})
    );
    // Case is ignored on both sides; the query is trimmed.
    let needle = search("q=%20needle-OLD%20");
    assert_eq!(needle["job_ids"], json!([]));
    let more = search(&format!(
        "q=needle-old&cursor={}",
        needle["next_cursor"].as_str().unwrap()
    ));
    assert_eq!(more["job_ids"], json!(["1"]));
    assert_eq!(search("q=sub%2Fb")["job_ids"], json!(["34"]));
    // `until` bounds the scan.
    assert_eq!(
        search("q=TAKE.wav&until=34"),
        json!({"job_ids":["34"],"next_cursor":null,"scanned_jobs":1})
    );
    // A cursor is bound to its query, `until` and instance.
    for q in [
        format!("q=needle-old&cursor={cursor}"),
        format!("q=run-7&until=2&cursor={cursor}"),
        format!("q=run-7&cursor=c1.{}.d.5", "f".repeat(32)),
        format!(
            "q=run-7&cursor=c1.{}.s.{}.0.5",
            "f".repeat(32),
            cursor.split('.').nth(3).unwrap()
        ),
    ] {
        let r = get(&q);
        assert_eq!(
            (r.status, r.json()),
            (400, json!({"error":"invalid_cursor"})),
            "{q}"
        );
    }
    for q in [
        "",
        "q=",
        "q=%zz",
        "q=a&q=b",
        "q=a&order=desc",
        "q=%0A",
        "q=x&until=0",
    ] {
        let r = get(q);
        assert_eq!(
            (r.status, r.json()),
            (400, json!({"error":"invalid_query"})),
            "{q:?}"
        );
    }
    assert_eq!(
        a.call("POST", &path("q=x"), &format!("Cookie: {cookie}\r\n"), &[])
            .status,
        405
    );
    // A read marked as interaction needs the session's CSRF token.
    let marked = |extra: &str| {
        a.session_path(
            &path("q=run-7"),
            &cookie,
            &format!(
                "Mover-Admin-Activity: interaction\r\nOrigin: {}\r\n{extra}",
                a.origin()
            ),
        )
        .status
    };
    assert_eq!(marked(""), 403);
    assert_eq!(marked("Mover-CSRF-Token: wrong\r\n"), 403);
    assert_eq!(marked(&format!("Mover-CSRF-Token: {csrf}\r\n")), 200);
    f.stop();
}

#[test]
fn queued_native_tls_producers_preserve_admin_and_private_operator_capacity() {
    let _suite = crate::test_support::enter();
    if !cfg!(feature = "nfs-qualification") {
        eprintln!("SKIP: full producer FIFO rendezvous requires nfs-qualification");
        return;
    }
    struct Resume(PathBuf);
    impl Drop for Resume {
        fn drop(&mut self) {
            let _ = fs::write(self.0.join("go"), b"");
        }
    }
    let (mut f, a) = admin_fixture();
    // Allocation is unreachable for a missing payload: source_file_missing is
    // returned before the qualification rendezvous can be reached.
    prepare_payload(&f);
    f.stop();
    let rendezvous = f.root.join("producer-fifo");
    fs::create_dir(&rendezvous).unwrap();
    mode(&rendezvous, 0o700);
    let _resume = Resume(rendezvous.clone());
    f.start_paused(Some(("claim_allocate", &rendezvous)));
    let mut body = f.input();
    body["files"] = json!(["a"]);
    body["expected_sizes_bytes"] = json!({"a":"5"});
    let bytes = request(
        "POST",
        "/api/v2/jobs",
        &format!("localhost:{}", f.address.port()),
        "",
        &serde_json::to_vec(&body).unwrap(),
    );
    let mut config = ClientConfig::builder_with_provider(tls::provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_root_certificates(roots("ca.der"))
        .with_client_auth_cert(vec![certificate("client.der")], key("client.key.der"))
        .unwrap();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    config.resumption = Resumption::disabled();
    let config = Arc::new(config);
    let mut clients = Vec::new();
    for n in 0..6 {
        let socket = std::net::TcpStream::connect_timeout(
            &f.address,
            crate::test_support::client_timeout(Duration::from_secs(5)),
        )
        .unwrap();
        socket
            .set_read_timeout(Some(crate::test_support::client_timeout(
                Duration::from_secs(20),
            )))
            .unwrap();
        socket
            .set_write_timeout(Some(crate::test_support::client_timeout(
                Duration::from_secs(5),
            )))
            .unwrap();
        let connection = rustls::ClientConnection::new(
            config.clone(),
            ServerName::try_from("localhost").unwrap(),
        )
        .unwrap();
        let mut stream = rustls::StreamOwned::new(connection, socket);
        stream.write_all(&bytes).unwrap();
        stream.flush().unwrap();
        clients.push(stream);
        if n == 0 {
            let until =
                Instant::now() + crate::test_support::client_timeout(Duration::from_secs(10));
            while !rendezvous.join("ready").exists() {
                assert!(
                    Instant::now() < until,
                    "first producer did not enter claim allocation: {}",
                    fs::read_to_string(f.root.join("service.log")).unwrap()
                );
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }
    // One active producer and five other authenticated requests own all six
    // producer TLS jobs. The separate admin reservation must remain usable.
    assert!(!rendezvous.join("go").exists());
    let login = a.login("admin", PASSWORD);
    assert_eq!(login.status, 200);
    let cookie = login.cookie();
    assert_eq!(a.session_path("/api/v2/jobs/1", &cookie, "").status, 200);
    assert_eq!(f.operator("/healthz").0, 200);
    fs::write(rendezvous.join("go"), b"").unwrap();
    for mut stream in clients {
        let mut out = Vec::new();
        stream.read_to_end(&mut out).unwrap(); // Timeout is always failure evidence.
        let (code, reply) = response(&out);
        assert!(
            code == 202
                || (code == 503
                    && matches!(
                        reply["error"].as_str(),
                        Some("service_busy" | "handoff_pending")
                    )),
            "{code}: {reply}"
        );
    }
    assert_eq!(f.https("POST", "/api/v2/jobs", "", &body).0, 202);
    wait_commit(&f);
    f.stop();
}

#[test]
fn admin_descriptor_failure_drops_only_one_connection_and_keeps_serving() {
    if !cfg!(feature = "nfs-qualification") {
        return;
    }
    for fault in ["admin_into_std", "admin_clone"] {
        let (mut f, admin) = admin_fixture();
        f.stop();
        f.start_handoff_fault(fault);
        let bytes = request(
            "GET",
            "/api/v2/admin/session",
            &format!("localhost:{}", admin.port),
            "",
            &[],
        );
        assert!(admin.try_raw(&bytes).is_err());
        assert!(f.child.as_mut().unwrap().try_wait().unwrap().is_none());
        assert_eq!(admin.try_raw(&bytes).unwrap().status, 401);
        assert_eq!(f.operator("/healthz").0, 200);
        assert_eq!(f.https("GET", "/api/v2/jobs", "", &Value::Null).0, 405);
        assert!(
            fs::read_to_string(f.root.join("service.log"))
                .unwrap()
                .contains("listener=admin_tls_handoff errno=Some(24)")
        );
        f.stop();
    }
}
