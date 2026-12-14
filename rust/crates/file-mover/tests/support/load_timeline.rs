//! Test-process observations, never fabricated service scheduler timestamps.
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const EVENTS: usize = 128;
const SERVICE_EVENTS: usize = 128;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    SendersReleased,
    LateWriteStarted,
    LateFileWritten,
    LateWriteFinished,
    SourceClaimObserved,
    HandoffObserved,
    ProbeStateChangeObserved,
    WindowExit,
    NoTimerHandoff,
}
#[derive(Clone)]
struct Row {
    phase: Phase,
    at: Instant,
    job: Option<u64>,
    file: Option<usize>,
}
struct Window {
    start: Instant,
    end: Instant,
    first_missing: Instant,
    settle: Duration,
    logging_off: bool,
    exited: Option<Instant>,
    clock_load_ms: u128,
    clock_unix_ms: Option<u128>,
}
#[derive(Default)]
pub(super) struct Timeline {
    window: Option<Window>,
    rows: VecDeque<Row>,
    omitted: usize,
    milestones: Vec<Row>,
    milestones_omitted: usize,
}
impl Timeline {
    pub(super) fn begin(
        &mut self,
        start: Instant,
        end: Instant,
        first_missing: Instant,
        settle: Duration,
        logging_off: bool,
    ) {
        let clock_load_ms = start.elapsed().as_millis();
        let clock_unix_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .map(|d| d.as_millis());
        self.window = Some(Window {
            start,
            end,
            first_missing,
            settle,
            logging_off,
            exited: None,
            clock_load_ms,
            clock_unix_ms,
        });
        self.rows.clear();
        self.omitted = 0;
        self.milestones.clear();
        self.milestones_omitted = 0;
    }
    pub(super) fn record(
        &mut self,
        phase: Phase,
        at: Instant,
        job: Option<u64>,
        file: Option<usize>,
    ) {
        let Some(window) = self.window.as_mut() else {
            return;
        };
        if phase == Phase::WindowExit {
            if window.exited.is_some() {
                return;
            }
            window.exited = Some(at);
        }
        let row = Row {
            phase,
            at,
            job,
            file,
        };
        if phase != Phase::ProbeStateChangeObserved
            && !self
                .milestones
                .iter()
                .any(|r| (r.phase, r.job, r.file) == (phase, job, file))
        {
            if self.milestones.len() < EVENTS {
                self.milestones.push(row.clone());
            } else {
                self.milestones_omitted += 1;
            }
        }
        if self.rows.len() == EVENTS {
            self.rows.pop_front();
            self.omitted += 1;
        }
        self.rows.push_back(row);
    }
    pub(super) fn snapshot(&self, now: Instant) -> Option<(Value, Vec<Value>)> {
        let w = self.window.as_ref()?;
        let after = |at: Instant| at.saturating_duration_since(w.start).as_millis();
        let event = |row: &Row| {
            json!({
                "phase":format!("{:?}",row.phase),"load_ms":after(row.at),
                "job":row.job,"file":row.file
            })
        };
        let summary = json!({
            "clock":"monotonic milliseconds relative to load_window_start=0",
            "load_window_start_ms":0,
            "planned_load_end_ms":after(w.end),
            "clock_correlation":{"load_ms":w.clock_load_ms,"unix_millis":w.clock_unix_ms,
                "scope":"test-side paired sampling; wall clock may jump"},
            "actual_window_exit_ms":w.exited.map(after),
            "reported_at_ms":after(now),
            "first_missing_before_load_ms":
                w.start.saturating_duration_since(w.first_missing).as_millis(),
            "configured_settle_ms":w.settle.as_millis(),
            "service_logging_off":w.logging_off,
            "event_limit":EVENTS,"events_omitted":self.omitted,
            "milestone_limit":EVENTS,"milestones_omitted":self.milestones_omitted,
            "pinned_milestones":self.milestones.iter().map(event).collect::<Vec<_>>(),
            "timer_retry_due":"unobservable: private JobState.due; no runtime test IPC",
            "retry_discovery_passes":
                "existing service log events only; not exposed with logging OFF",
            "writer_queue_depths":"unobservable: no existing runtime counter endpoint",
            "claim_lane_waits":"unobservable: no existing runtime counter endpoint",
            "claim_time_scope":
                "first absent-name probe completion; upper bound, not exact rename time",
            "status_observations":concat!(
                "late-status progress rows reuse existing replies/last_seen_at; ",
                "not discovery-pass proof")
        });
        let rows = self.rows.iter().map(event).collect();
        Some((summary, rows))
    }
}

/// Extract fixed codes/numbers only from the already captured stderr tail.
/// Never enable logging or echo raw log text, details, paths, tokens or values.
pub(super) fn service_events(text: &str) -> (Vec<Value>, usize) {
    let mut rows = VecDeque::new();
    let mut omitted = 0;
    for line in text.lines() {
        let field = |name: &str| line.split_whitespace().find_map(|f| f.strip_prefix(name));
        let Some(code) = field("code=") else {
            continue;
        };
        let outcome = match code {
            "retry_discovery_started" | "claim_timer_pass_started" => "started",
            "retry_discovery_finished" => "discovery_ok",
            "missing_retry_discovery_failed" => "discovery_error",
            "claim_timer_pass_finished" | "retry_job_finished" => "returned_not_success_proof",
            "retry_job_started" | "retry_snapshot_started" => "started",
            "retry_snapshot_finished" => "snapshot_available",
            "retry_snapshot_unavailable" => "snapshot_unavailable",
            "retry_job_not_due" => "skipped_not_due",
            "missing_retry_failed" => "retry_error",
            _ => continue,
        };
        let unix_ms = field("time=").and_then(|time| {
            let (seconds, millis) = time.split_once('.')?;
            if millis.len() != 3 || !millis.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            Some(u128::from(seconds.parse::<u64>().ok()?) * 1000 + millis.parse::<u128>().ok()?)
        });
        if rows.len() == SERVICE_EVENTS {
            rows.pop_front();
            omitted += 1;
        }
        rows.push_back(json!({"code":code,"outcome":outcome,"unix_millis":unix_ms,
            "count":field("count=").and_then(|s|s.parse::<u64>().ok()),
            "job":field("job=").and_then(|s|s.parse::<u64>().ok()),
            "file":field("file=").and_then(|s|s.parse::<usize>().ok())}));
    }
    (rows.into_iter().collect(), omitted)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_timeline_pins_window_and_does_not_invent_private_due_or_waits() {
        let start = Instant::now();
        let mut timeline = Timeline::default();
        timeline.begin(
            start,
            start + Duration::from_secs(45),
            start,
            Duration::from_secs(1),
            true,
        );
        for _ in 0..EVENTS + 3 {
            timeline.record(Phase::LateFileWritten, start, Some(2), Some(0));
        }
        let exit = start + Duration::from_secs(46);
        timeline.record(Phase::WindowExit, exit, None, None);
        timeline.record(
            Phase::WindowExit,
            exit + Duration::from_secs(10),
            None,
            None,
        );
        let (summary, events) = timeline.snapshot(exit).unwrap();
        assert_eq!(summary["planned_load_end_ms"], 45_000);
        assert_eq!(summary["actual_window_exit_ms"], 46_000);
        assert_eq!(summary["events_omitted"], 4);
        assert_eq!(events.len(), EVENTS);
        assert!(
            summary["timer_retry_due"]
                .as_str()
                .unwrap()
                .contains("unobservable")
        );
        assert!(
            summary["claim_lane_waits"]
                .as_str()
                .unwrap()
                .contains("unobservable")
        );
    }
    #[test]
    fn late_file_milestone_survives_probe_history_eviction() {
        let start = Instant::now();
        let mut timeline = Timeline::default();
        timeline.begin(
            start,
            start + Duration::from_secs(45),
            start,
            Duration::from_secs(1),
            true,
        );
        timeline.record(Phase::LateFileWritten, start, Some(2), Some(0));
        for _ in 0..EVENTS + 2 {
            timeline.record(Phase::ProbeStateChangeObserved, start, Some(2), Some(0));
        }
        let (summary, events) = timeline.snapshot(start).unwrap();
        assert_eq!(events.len(), EVENTS);
        assert_eq!(summary["events_omitted"], 3);
        let pinned = summary["pinned_milestones"].as_array().unwrap();
        assert_eq!(pinned.len(), 1);
        assert_eq!(pinned[0]["phase"], "LateFileWritten");
        assert_eq!(pinned[0]["load_ms"], 0);
        assert_eq!(pinned[0]["job"], 2);
    }
    #[test]
    fn service_event_filter_keeps_only_fixed_codes_and_validated_numbers() {
        let secret = "SECRET_PATH_TOKEN";
        let text = format!(
            "time=123.456 code=retry_discovery_started job=2 file=0 detail={secret}\n\
             time=124.001 code=retry_discovery_finished job=2 password={secret}\n\
             time={secret} code=missing_retry_discovery_failed job={secret} file={secret}\n\
             code={secret} detail={secret}\n"
        );
        let (events, omitted) = service_events(&text);
        assert_eq!(omitted, 0);
        assert_eq!(events.len(), 3);
        assert_eq!(events[0]["unix_millis"], 123_456);
        assert_eq!(events[1]["outcome"], "discovery_ok");
        assert_eq!(events[2]["unix_millis"], Value::Null);
        assert_eq!(events[2]["job"], Value::Null);
        assert!(!serde_json::to_string(&events).unwrap().contains(secret));
        let (events, omitted) = service_events(&text.repeat(SERVICE_EVENTS));
        assert_eq!(events.len(), SERVICE_EVENTS);
        assert_eq!(omitted, SERVICE_EVENTS * 2);
        assert!(service_events("").0.is_empty());
    }
}
