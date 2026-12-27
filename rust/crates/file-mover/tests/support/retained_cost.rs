//! Real daemon timing with logical retained history; explicitly opt-in, WSL only.
use super::*;

fn seed(f: &Fixture, rows: usize) {
    assert!([0, 16_384, 2_560_000].contains(&rows));
    let old = f.root.join("state");
    let state = f.root.join("systemd-retained-benchmark");
    std::fs::rename(&old, &state).unwrap();
    let path = f.root.join("config.json");
    let mut config: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    config["state_database"] = json!(state.join("jobs.sqlite"));
    config["max_retained_jobs"] = json!(20_000);
    config["max_retained_bytes"] = json!(u64::MAX);
    std::fs::write(&path, serde_json::to_vec(&config).unwrap()).unwrap();
    let scripts = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../scripts");
    let output = Command::new("python3")
        .env("PYTHONPATH", scripts)
        .args([
            "-c",
            "import json,sys; from pathlib import Path; from systemd_history import populate; \
             c=json.loads(Path(sys.argv[1]).read_text(encoding='utf-8')); \
             populate(Path(c['state_database']),c,int(sys.argv[2]),256)",
        ])
        .arg(path)
        .arg((rows / 256).to_string())
        .output()
        .expect("benchmark requires existing Python3/SQLite fixture tooling in WSL");
    assert!(output.status.success(), "history seed: {output:?}");
}

fn request(f: &Fixture, bytes: &[u8]) -> std::io::Result<(u16, Value)> {
    let mut stream = TcpStream::connect_timeout(&f.address, Duration::from_secs(2))?;
    stream.set_read_timeout(Some(Duration::from_secs(15)))?;
    stream.set_write_timeout(Some(Duration::from_secs(15)))?;
    stream.write_all(bytes)?;
    let mut reply = String::new();
    stream.take(1_048_577).read_to_string(&mut reply)?;
    let invalid = || std::io::Error::other("invalid benchmark HTTP response; body withheld");
    if reply.len() > 1_048_576 {
        return Err(invalid());
    }
    let (head, body) = reply.split_once("\r\n\r\n").ok_or_else(invalid)?;
    let code = head
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(invalid)?;
    Ok((code, serde_json::from_str(body).map_err(|_| invalid())?))
}

#[test]
#[ignore = "real 256-file delivery measurement at retention scale; explicit WSL run only"]
fn retained_bytes_real_job_delivery_benchmark() {
    let cases = match std::env::var("FILE_MOVER_TEST_RETAINED_ROWS") {
        Ok(value) => vec![value.parse::<usize>().unwrap()],
        Err(std::env::VarError::NotPresent) => vec![0, 16_384, 2_560_000],
        Err(error) => panic!("retained rows: {error}"),
    };
    for rows in cases {
        let mut f = Fixture::new(3600);
        f.stop();
        provision_destination(&f);
        seed(&f, rows);
        let executable = std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap();
        let startup = Instant::now();
        // Measurement budget only. The ordinary fixture remains at 10 seconds;
        // this includes full large-history preflight/validation, reported apart.
        f.start_command_with_budget(Command::new(executable), Duration::from_secs(1200));
        let startup_ms = startup.elapsed().as_millis();
        let names: Vec<_> = (0..256).map(|i| format!("new-{i:03}")).collect();
        for name in &names {
            f.write(name, b"retained benchmark payload");
        }
        let input = f.input("retained-byte-bench", json!(names));
        let id = (rows / 256 + 1).to_string();
        f.destinations
            .borrow_mut()
            .insert(id.clone(), input["recording_id"].as_str().unwrap().into());
        // Report inability to finish rather than silently relaxing a product
        // timeout. Client request deadlines and the daemon budgets are unchanged.
        let began = Instant::now();
        let until = began + Duration::from_secs(1800);
        let mut codes = BTreeMap::<u16, usize>::new();
        let mut transport_errors = 0;
        let mut accepted_ms = None;
        let mut committed_ms = None;
        let mut last_state = String::new();
        let mut last_condition = String::new();
        while Instant::now() < until {
            if accepted_ms.is_none() {
                match request(&f, &post_bytes(&input)) {
                    Ok((code, body)) => {
                        *codes.entry(code).or_default() += 1;
                        if code == 202 {
                            assert_accepted(&body, input["recording_id"].as_str().unwrap());
                            accepted_ms = Some(began.elapsed().as_millis());
                        } else {
                            assert!(matches!(code, 409 | 503), "unexpected status {code}");
                        }
                    }
                    Err(_) => transport_errors += 1,
                }
            }
            let read = format!("GET /api/v2/jobs/{id} HTTP/1.1\r\nHost: h\r\n\r\n");
            if let Ok((200, current)) = request(&f, read.as_bytes()) {
                last_state = current["state"].as_str().unwrap_or("unknown").to_owned();
                last_condition = current["condition"]
                    .as_str()
                    .unwrap_or("unknown")
                    .to_owned();
                if last_state == "Committed" {
                    committed_ms = Some(began.elapsed().as_millis());
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        if committed_ms.is_some() {
            for name in &names {
                assert_eq!(
                    std::fs::read(f.destination(&id, name)).unwrap(),
                    b"retained benchmark payload"
                );
            }
        }
        eprintln!(
            "RETAINED_DELIVERY source_rows={rows} files=256 startup_ms={startup_ms} \
             accepted_ms={accepted_ms:?} committed_ms={committed_ms:?} \
             admission_codes={codes:?} transport_errors={transport_errors} \
             state={last_state:?} condition={last_condition:?} \
             measurement_bound_s=1800 logical_history=true physical_new_files=true"
        );
        f.stop();
    }
}
