//! Deterministic authored corpus through the real producer and config boundaries.
use super::*;
use std::{fs, os::unix::fs::MetadataExt};

const PRIVATE: &str = "JSON_CORPUS_PRIVATE_78";
const CASES: &[(&str, &[u8])] = &[
    (
        "deep-array",
        include_bytes!("../corpus/json/deep-array.json"),
    ),
    (
        "deep-object",
        include_bytes!("../corpus/json/deep-object.json"),
    ),
    (
        "duplicate-known",
        include_bytes!("../corpus/json/duplicate-known.json"),
    ),
    (
        "duplicate-escaped",
        include_bytes!("../corpus/json/duplicate-escaped.json"),
    ),
    (
        "huge-integer",
        include_bytes!("../corpus/json/huge-integer.json"),
    ),
    (
        "huge-exponent",
        include_bytes!("../corpus/json/huge-exponent.json"),
    ),
    (
        "invalid-utf8",
        include_bytes!("../corpus/json/invalid-utf8.bin"),
    ),
    (
        "surrogate-high",
        include_bytes!("../corpus/json/surrogate-high.json"),
    ),
    (
        "surrogate-low",
        include_bytes!("../corpus/json/surrogate-low.json"),
    ),
    (
        "trailing-data",
        include_bytes!("../corpus/json/trailing-data.json"),
    ),
    ("bom-utf8", include_bytes!("../corpus/json/bom-utf8.json")),
    ("bom-utf16", include_bytes!("../corpus/json/bom-utf16.bin")),
    (
        "unknown-field",
        include_bytes!("../corpus/json/unknown-field.json"),
    ),
    ("oversize", include_bytes!("../corpus/json/oversize.json")),
];

fn render(raw: &[u8], base: &Value) -> Vec<u8> {
    let marker = b"__BASE_FIELDS__";
    let Some(at) = raw.windows(marker.len()).position(|w| w == marker) else {
        return raw.to_vec();
    };
    let base = serde_json::to_vec(base).unwrap();
    let mut body = raw[..at].to_vec();
    body.extend_from_slice(&base[1..base.len() - 1]);
    body.extend_from_slice(&raw[at + marker.len()..]);
    body
}

fn expectations(name: &str) -> (&'static str, &'static str) {
    match name {
        "deep-array" | "deep-object" | "duplicate-known" | "duplicate-escaped" => {
            ("invalid_json", "invalid configuration schema")
        }
        "huge-integer" | "unknown-field" => ("invalid_submission", "invalid configuration schema"),
        "huge-exponent" => ("invalid_submission", "invalid configuration JSON"),
        "invalid-utf8" | "surrogate-high" | "surrogate-low" | "trailing-data" | "bom-utf8"
        | "bom-utf16" => ("invalid_json", "invalid configuration JSON"),
        "oversize" => ("request_too_large", "configuration exceeds 16384 bytes"),
        _ => panic!("case needs explicit decoder expectations"),
    }
}

fn documents(name: &str, raw: &[u8], base: &Value, config: bool) -> (Vec<u8>, Vec<u8>) {
    let numeric = matches!(name, "huge-integer" | "huge-exponent");
    let field = match name {
        "deep-array" | "deep-object" => Some(if config { "generator_id" } else { "files" }),
        "invalid-utf8" | "surrogate-high" | "surrogate-low" => Some("generator_id"),
        _ if numeric => Some(if config {
            "max_retained_bytes"
        } else {
            "expected_sizes_bytes"
        }),
        _ => None,
    };
    let mut control = base.clone();
    if numeric {
        if config {
            control["max_retained_bytes"] = json!(1);
        } else {
            let key = base["files"][0].as_str().unwrap();
            control["expected_sizes_bytes"] = json!({(key): "1"});
        }
    }
    let positive = serde_json::to_vec(&control).unwrap();
    let Some(field) = field else {
        if name == "bom-utf16" {
            let units: Vec<_> = raw[2..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_le_bytes(*pair))
                .collect();
            let template = String::from_utf16(&units).unwrap();
            let utf8 = String::from_utf8(render(template.as_bytes(), &control)).unwrap();
            let mut body = raw[..2].to_vec();
            for unit in utf8.encode_utf16() {
                body.extend_from_slice(&unit.to_le_bytes());
            }
            return (body, positive);
        }
        return (render(raw, &control), positive);
    };
    control.as_object_mut().unwrap().remove(field);
    let fields = serde_json::to_vec(&control).unwrap();
    let mut body = fields[..fields.len() - 1].to_vec();
    body.extend_from_slice(format!(",\"{field}\":").as_bytes());
    if numeric && !config {
        // Producer sizes are canonical decimal strings, never JSON numbers.
        let key = serde_json::to_string(base["files"][0].as_str().unwrap()).unwrap();
        body.extend_from_slice(format!("{{{key}:\"").as_bytes());
        body.extend_from_slice(raw);
        body.extend_from_slice(b"\"}");
    } else {
        body.extend_from_slice(raw);
    }
    body.push(b'}');
    (body, positive)
}

fn namespace(f: &Fixture) -> Vec<std::ffi::OsString> {
    let mut names: Vec<_> = fs::read_dir(f.root.join("source/.file-mover"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    names.sort();
    names
}

#[test]
fn adversarial_json_corpus_refuses_producer_inputs_without_echo_or_custody_effects() {
    use mover_fs::recording_codec::{CodecError, decode_producer};
    let mut f = Fixture::new(300);
    f.write(PRIVATE, b"untouched producer bytes");
    let source = f.root.join("source/current").join(PRIVATE);
    let before = fs::metadata(&source).unwrap();
    let names = namespace(&f);
    let valid = f.input("json-corpus", json!([PRIVATE]));
    assert!(decode_producer(&serde_json::to_vec(&valid).unwrap()).is_ok());
    for (name, raw) in CASES {
        let (body, control) = documents(name, raw, &valid, false);
        assert!(
            decode_producer(&control).is_ok(),
            "{name}: positive producer control"
        );
        let (expected_code, _) = expectations(name);
        let began = Instant::now();
        if body.len() > 65536 {
            let error = decode_producer(&body).expect_err("oversize producer input must refuse");
            assert_eq!(error, CodecError::TooLarge, "{name}");
            assert!(!error.to_string().contains(PRIVATE), "{name}");
        }
        let mut request = format!(
            concat!(
                "POST /api/v2/jobs HTTP/1.1\r\nHost: localhost\r\n",
                "Content-Type: application/json\r\nContent-Length: {}\r\n\r\n"
            ),
            body.len()
        )
        .into_bytes();
        // The real codec above sees the full oversize body. HTTP must refuse
        // its declared length without waiting for bytes or risking a TCP reset.
        if body.len() <= 65536 {
            request.extend_from_slice(&body);
        }
        let mut stream = TcpStream::connect(f.address).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(15)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(15)))
            .unwrap();
        stream.write_all(&request).unwrap();
        let mut reply = String::new();
        stream.take(4097).read_to_string(&mut reply).unwrap();
        assert!(reply.len() <= 4096, "{name}: response exceeded bound");
        assert!(!reply.contains(PRIVATE), "{name}: response echoed input");
        let (head, text) = reply.split_once("\r\n\r\n").unwrap();
        let expected = if body.len() > 65536 { "413" } else { "400" };
        assert_eq!(head.split_whitespace().nth(1), Some(expected), "{name}");
        let response: Value = serde_json::from_str(text).unwrap();
        assert_producer_error(&response);
        assert_eq!(response["retryable"], false, "{name}");
        assert!(response["recording_id"].is_null(), "{name}");
        assert!(response["retry_after_seconds"].is_null(), "{name}");
        assert_eq!(response["error"].as_str(), Some(expected_code), "{name}");
        assert!(
            began.elapsed() < Duration::from_secs(30),
            "{name}: refusal timeout"
        );
        assert!(
            f.child.as_mut().unwrap().try_wait().unwrap().is_none(),
            "{name}"
        );
        assert_eq!(namespace(&f), names, "{name}: allocation appeared");
        assert!(!f.root.join("destination").exists(), "{name}");
    }
    let mut stderr = f.child.as_mut().unwrap().stderr.take().unwrap();
    f.stop();
    let mut log = String::new();
    stderr.read_to_string(&mut log).unwrap();
    assert!(!log.contains(PRIVATE));
    let after = fs::metadata(&source).unwrap();
    assert_eq!(
        (after.ino(), after.nlink(), after.mode()),
        (before.ino(), before.nlink(), before.mode())
    );
    assert_eq!(
        (after.mtime(), after.mtime_nsec()),
        (before.mtime(), before.mtime_nsec())
    );
    assert_eq!(fs::read(source).unwrap(), b"untouched producer bytes");
    // The daemon is stopped: no second writer competes with it.
    let store = mover_store::Store::open_read_only(f.root.join("state/jobs.sqlite")).unwrap();
    let (jobs, more) = store.status_page(0, 1, false).unwrap();
    assert!(jobs.is_empty() && !more, "corpus must create no jobs");
}

fn check_config(path: &std::path::Path) -> std::process::Output {
    let mut child = Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap())
        .arg("--check-config")
        .arg(path)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("config corpus refusal timeout");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    child.wait_with_output().unwrap()
}

#[test]
fn adversarial_json_corpus_refuses_config_inputs_without_echo_or_opening_state() {
    let f = Fixture::uninitialized(300);
    let path = f.root.join("config.json");
    let valid: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let database = f.root.join("state/jobs.sqlite");
    fs::write(&database, b"invalid SQLite sentinel: never open").unwrap();
    let before = fs::metadata(&database).unwrap();
    let names = namespace(&f);
    let control = check_config(&path);
    assert!(control.status.success(), "valid config control must pass");
    assert!(control.stderr.is_empty());
    for (name, raw) in CASES {
        let (body, control) = documents(name, raw, &valid, true);
        fs::write(&path, control).unwrap();
        let positive = check_config(&path);
        assert!(positive.status.success(), "{name}: positive config control");
        assert!(positive.stderr.is_empty(), "{name}");
        let (_, expected_category) = expectations(name);
        fs::write(&path, body).unwrap();
        let output = check_config(&path);
        assert_eq!(output.status.code(), Some(1), "{name}: config must refuse");
        assert!(output.stdout.is_empty(), "{name}: unexpected stdout");
        assert!(
            output.stderr.len() <= 2048,
            "{name}: diagnostic exceeded bound"
        );
        let text = String::from_utf8(output.stderr).unwrap();
        assert!(!text.contains(PRIVATE), "{name}: diagnostic echoed input");
        let location = text
            .strip_prefix(&format!("file-mover: {}:", path.display()))
            .unwrap_or_else(|| panic!("{name}: unexpected diagnostic prefix"));
        let (line, message) = location.split_once(": ").unwrap();
        assert!(line.parse::<usize>().unwrap() > 0, "{name}");
        assert_eq!(
            message.trim_end_matches('\n'),
            expected_category,
            "{name}: wrong decoder category"
        );
        assert_eq!(
            fs::read(&database).unwrap(),
            b"invalid SQLite sentinel: never open"
        );
        assert_eq!(fs::metadata(&database).unwrap().ino(), before.ino());
        assert_eq!(fs::read_dir(f.root.join("state")).unwrap().count(), 1);
        assert_eq!(namespace(&f), names, "{name}: source namespace changed");
        assert!(!f.root.join("destination").exists(), "{name}");
    }
}
