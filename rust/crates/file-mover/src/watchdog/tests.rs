use super::*;
use std::ffi::OsStr;
#[test]
fn watchdog_environment_uses_negotiated_interval_and_only_matching_pid() {
    let timing = Timing::parse(Some(OsStr::new("120000000")), Some(OsStr::new("7")), 7)
        .unwrap()
        .unwrap();
    assert_eq!(timing.interval, Duration::from_secs(120));
    assert_eq!(timing.heartbeat, Duration::from_secs(30));
    assert_eq!(timing.freshness, Duration::from_secs(60));
    assert!(Timing::parse(None, None, 7).unwrap().is_none());
    assert!(
        Timing::parse(Some(OsStr::new("120000000")), Some(OsStr::new("8")), 7)
            .unwrap()
            .is_none()
    );
    assert!(
        Timing::parse(Some(OsStr::new("1")), None, 7)
            .unwrap()
            .is_some()
    );
    for bad in ["", "0", "-1", "abc", "18446744073709551616"] {
        assert!(Timing::parse(Some(OsStr::new(bad)), None, 7).is_err());
    }
    for bad in ["", "0", "-1", "abc"] {
        assert!(Timing::parse(Some(OsStr::new("120000000")), Some(OsStr::new(bad)), 7).is_err());
    }
}
#[test]
fn every_required_component_is_independent_and_missing_or_exited_never_becomes_healthy() {
    let keys = [
        Key::Writer,
        Key::Claim,
        Key::Timer,
        Key::Observer,
        Key::Reactor,
        Key::Control,
        Key::SourceSpace,
        Key::Delivery(0),
        Key::Reader(0),
        Key::Tls(0),
        Key::Tls(1),
    ];
    for removed in keys {
        let registry = Registry::new();
        registry.test_keys(&keys);
        let mut owners = Vec::new();
        for key in keys {
            owners.push((key, registry.register(key).unwrap()));
        }
        assert!(registry.seal());
        assert!(registry.register(Key::Reader(7)).is_err());
        for (_, owner) in &owners {
            owner.tick();
        }
        assert_eq!(
            registry.health(Instant::now(), Duration::from_secs(60)),
            Health::Fresh
        );
        owners.retain(|(key, _)| *key != removed);
        for (_, owner) in &owners {
            owner.tick();
        }
        assert_eq!(
            registry.health(Instant::now(), Duration::from_secs(60)),
            Health::Stale
        );
        assert_eq!(
            registry.stale_component(Instant::now(), Duration::from_secs(60)),
            Some(removed)
        );
    }
    let registry = Registry::new();
    registry.test_keys(&[Key::Writer]);
    assert!(!registry.seal());
    assert_eq!(
        registry.health(Instant::now(), Duration::from_secs(60)),
        Health::Stale
    );
}
#[test]
fn an_injected_clock_expiry_cannot_be_renewed_by_the_evaluator() {
    let registry = Registry::new();
    registry.test_keys(&[Key::Writer]);
    let owner = registry.register(Key::Writer).unwrap();
    owner.tick();
    assert!(registry.seal());
    let late = Instant::now() + Duration::from_secs(61);
    assert_eq!(
        registry.health(late, Duration::from_secs(60)),
        Health::Stale
    );
    assert_eq!(
        registry.health(late, Duration::from_secs(60)),
        Health::Stale
    );
}
