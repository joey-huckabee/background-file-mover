//! Shared primitive option definitions; cross-field safety stays in validators.
//! scripts/config_reference.py reads the deliberately literal options! rows.
#[derive(Clone, Copy)]
pub(crate) struct Number<T> {
    pub default: T,
    pub min: T,
    pub max: T,
}
impl<T: PartialOrd> Number<T> {
    pub fn accepts(&self, value: T) -> bool {
        value >= self.min && value <= self.max
    }
}
// Aggregate rotation capacity is independent of the per-file option bound.
pub(crate) const LOG_TOTAL_BYTES: u64 = 1073741824;

macro_rules! options {
    ($( $name:ident: $ty:ty = ($path:literal, $default:literal, $min:literal, $max:literal); )*) => {
        $(pub(crate) const $name: Number<$ty> = Number {
            default: $default,
            min: $min,
            max: $max,
        };)*
        #[cfg(test)]
        #[test]
        fn serde_defaults_follow_shared_definitions() {
            let mut input: serde_json::Value = serde_json::from_str(include_str!(
                "../../../config/local.example.json"
            ))
            .unwrap();
            input["source_space_admission"] = serde_json::json!({});
            input["admin_ingress"] = serde_json::json!({
                "bind": "127.0.0.1:9443",
                "authority": "localhost:9443",
                "server_certificates": [],
                "server_key": "/private/key",
                "server_ca_certificates": [],
                "account_directory": "/private/account"
            });
            $(
                let parts: Vec<_> = $path.split('.').collect();
                let mut object = &mut input;
                for part in &parts[..parts.len() - 1] {
                    object = &mut object[*part];
                }
                if let Some(object) = object.as_object_mut() {
                    object.remove(parts[parts.len() - 1]);
                }
            )*
            // Deserialize only: these placeholders never load credentials or open state.
            let config: crate::Config = serde_json::from_value(input).unwrap();
            let actual = serde_json::to_value(config).unwrap();
            $(
                let mut value = &actual;
                for part in $path.split('.') {
                    value = &value[part];
                }
                assert_eq!(value, &serde_json::json!($name.default), $path);
            )*
            assert_eq!(actual["check_expected_sizes"], false);
            assert_eq!(actual["delete_source_after_commit"], false);
        }
        #[cfg(test)]
        #[test]
        fn shared_numeric_defaults_and_edges() {
            $(
                assert!($name.accepts($name.default), $path);
                assert!($name.accepts($name.min), $path);
                assert!($name.accepts($name.max), $path);
                if let Some(below) = $name.min.checked_sub(1) {
                    assert!(!$name.accepts(below), $path);
                }
                if let Some(above) = $name.max.checked_add(1) {
                    assert!(!$name.accepts(above), $path);
                }
            )*
        }
    };
}
options! {
    DATABASE_READERS: u8 = ("database_readers", 2, 1, 8);
    SHUTDOWN: u32 = ("shutdown_wait_seconds", 60, 1, 3600);
    DELIVERY: u32 = ("delivery_concurrency", 1, 1, 8);
    FILE_DELIVERY: u32 = ("delivery_file_concurrency", 1, 1, 8);
    SETTLE: u32 = ("missing_file_settle_seconds", 5, 1, 300);
    RETRY: u32 = ("missing_file_retry_window_seconds", 300, 0, 4294967295);
    RETAINED_JOBS: u64 = ("max_retained_jobs", 64, 1, 18446744073709551615);
    RETAINED_BYTES: u64 = ("max_retained_bytes", 1099511627776, 1, 18446744073709551615);
    LOG_BYTES: u64 = ("logging.max_file_bytes", 67108864, 65536, 1073741824);
    LOG_FILES: u32 = ("logging.max_files", 16, 1, 20);
    IDLE: u32 = ("admin_ingress.inactivity_timeout_seconds", 1800, 1, 2147483647);
    SPACE_BYTES: u64 = ("source_space_admission.min_available_bytes", 0, 0, 18446744073709551615);
    SPACE_PERCENT: u8 = ("source_space_admission.min_available_percent", 0, 0, 100);
    SPACE_AGE: u64 = ("source_space_admission.max_sample_age_seconds", 5, 1, 60);
    SPACE_TIMEOUT: u64 = ("source_space_admission.probe_timeout_seconds", 2, 1, 60);
}
