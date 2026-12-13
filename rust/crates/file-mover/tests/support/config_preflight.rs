//! Actual CLI controls: config validation must not construct service resources.
use super::*;
use std::{
    fs,
    os::unix::{fs::MetadataExt, net::UnixDatagram},
};

fn check(path: &std::path::Path) -> std::process::Output {
    Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap())
        .arg("--check-config")
        .arg(path)
        .output()
        .unwrap()
}

#[test]
fn config_only_preflight_never_opens_state_binds_or_loads_credentials() {
    let f = Fixture::uninitialized(300);
    let path = f.root.join("config.json");
    let mut value: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let db = f.root.join("state/jobs.sqlite");
    fs::write(&db, b"not SQLite: preflight must not inspect this").unwrap();
    let before = fs::metadata(&db).unwrap();
    let occupied = TcpListener::bind(f.address).unwrap();
    let notification = f.root.join("notify.sock");
    let socket = UnixDatagram::bind(&notification).unwrap();
    socket.set_nonblocking(true).unwrap();
    let credentials = f.root.join("credentials");
    let operator = f.root.join("operator");
    let log = f.root.join("logs/service.log");
    value["native_ingress"] = json!({
        "transport":"https", "operator_socket":operator.join("api.sock"),
        "authority":format!("localhost:{}",f.address.port()),
        "server_certificates":[credentials.join("server.der")],
        "server_key":credentials.join("server.key.der"),
        "server_ca_certificates":[credentials.join("ca.der")],
        "client_ca_certificates":[credentials.join("ca.der")],
        "clients":[{"sha256":"a".repeat(64),"generator_id":"recorder"}]
    });
    value["logging"] = json!({"enabled":true,"level":"info","file":log});
    fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
    let result = Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap())
        .arg("--check-config")
        .arg(&path)
        .env("NOTIFY_SOCKET", &notification)
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    assert_eq!(
        result.stdout,
        b"Configuration valid (syntax and options only).\n"
    );
    assert!(result.stderr.is_empty());
    assert_eq!(
        fs::read(&db).unwrap(),
        b"not SQLite: preflight must not inspect this"
    );
    assert_eq!(fs::metadata(&db).unwrap().ino(), before.ino());
    assert_eq!(fs::read_dir(f.root.join("state")).unwrap().count(), 1);
    for missing in [
        &credentials,
        &operator,
        &f.root.join("logs"),
        &f.root.join("destination"),
    ] {
        assert!(!missing.exists());
    }
    assert_eq!(
        socket
            .recv(&mut [0; 128])
            .expect_err("no notification expected")
            .kind(),
        std::io::ErrorKind::WouldBlock
    );
    drop(occupied);
    value["state_database"] = json!(f.root.join("absent-state/jobs.sqlite"));
    fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
    assert!(check(&path).status.success());
    assert!(!f.root.join("absent-state").exists());
}

#[test]
fn config_only_diagnostics_hide_values_and_validate_semantics_and_arguments() {
    let f = Fixture::uninitialized(300);
    let path = f.root.join("config.json");
    let mut invalid: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    invalid["database_readers"] = json!(0);
    fs::write(&path, serde_json::to_vec(&invalid).unwrap()).unwrap();
    let result = check(&path);
    assert_eq!(result.status.code(), Some(1));
    assert!(result.stdout.is_empty());
    assert!(
        String::from_utf8(result.stderr)
            .unwrap()
            .contains(":1: database_readers")
    );
    for bytes in [
        b"{\n \"PRIVATE_UNKNOWN_FIELD\": \"PRIVATE_VALUE\"\n}".to_vec(),
        b"{\n\"generator_id\": \"PRIVATE_VALUE\",\n BROKEN}".to_vec(),
        vec![b'x'; 16385],
    ] {
        fs::write(&path, bytes).unwrap();
        let result = check(&path);
        assert_eq!(result.status.code(), Some(1));
        assert!(result.stdout.is_empty());
        let text = String::from_utf8(result.stderr).unwrap();
        assert!(text.contains(&format!("{}:", path.display())));
        assert!(!text.contains("PRIVATE_UNKNOWN_FIELD"));
        assert!(!text.contains("PRIVATE_VALUE"));
    }
    fs::write(&path, b"{\nBROKEN}").unwrap();
    assert!(
        String::from_utf8(check(&path).stderr)
            .unwrap()
            .contains(":2: invalid configuration JSON")
    );
    fs::remove_file(&path).unwrap();
    assert!(
        String::from_utf8(check(&path).stderr)
            .unwrap()
            .contains(":1: configuration file could not be opened")
    );
    let result = Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap())
        .args(["--check-config", path.to_str().unwrap(), "extra"])
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(1));
    assert!(String::from_utf8(result.stderr).unwrap().contains("usage:"));
    let result = Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap())
        .arg("--check-config")
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(1));
    assert!(String::from_utf8(result.stderr).unwrap().contains("usage:"));
    assert!(fs::read_dir(f.root.join("state")).unwrap().next().is_none());
}

#[test]
fn startup_and_preflight_share_config_limits_decode_and_option_validation() {
    let f = Fixture::uninitialized(300);
    let path = f.root.join("config.json");
    let mut invalid: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    invalid["database_readers"] = json!(0);
    for (bytes, startup_message, check_message) in [
        (
            serde_json::to_vec(&invalid).unwrap(),
            "database_readers must be an integer from 1 through 8",
            ":1: database_readers must be an integer from 1 through 8",
        ),
        (
            vec![b' '; 16385],
            "configuration too large",
            ":1: configuration exceeds 16384 bytes",
        ),
        (
            b"{\nBROKEN}".to_vec(),
            "key must be a string",
            ":2: invalid configuration JSON",
        ),
    ] {
        fs::write(&path, bytes).unwrap();
        let startup = Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap())
            .arg(&path)
            .output()
            .unwrap();
        let preflight = check(&path);
        assert_eq!(startup.status.code(), Some(1));
        assert_eq!(preflight.status.code(), Some(1));
        assert!(
            String::from_utf8(startup.stderr)
                .unwrap()
                .contains(startup_message)
        );
        assert!(
            String::from_utf8(preflight.stderr)
                .unwrap()
                .contains(check_message)
        );
        assert!(startup.stdout.is_empty());
        assert!(preflight.stdout.is_empty());
        assert!(fs::read_dir(f.root.join("state")).unwrap().next().is_none());
    }
}
