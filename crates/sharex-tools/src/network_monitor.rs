//! Network monitor (`legacy/ShareX.Tools/Tools/NetworkMonitor`): pings a target every few seconds, keeps the
//! latency samples and the connected and disconnected events, and writes the events to a log file. This is the
//! tool's logic only, no window:
//!
//! - [`probe`] is `NetworkMonitorProbe.ProbeAsync`: an ICMP echo to every endpoint of the target at once, and the
//!   fastest reply wins.
//! - [`Monitor`] is the state of `NetworkMonitorViewModel`: the samples of the last 24 hours, the newest 1000
//!   events, the connection state and the status line, the summary cards and the chart's scale.
//! - [`EventLog`] is `NetworkMonitorEventLog`: `NetworkMonitor.log` in the logs folder.

use chrono::{DateTime, Local, TimeDelta};
use std::collections::VecDeque;
use std::io::Write;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// A host to ping (`NetworkMonitorEndpoint`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Endpoint {
    pub name: &'static str,
    pub host: Ipv4Addr,
}

const CLOUDFLARE: Endpoint = Endpoint { name: "Cloudflare", host: Ipv4Addr::new(1, 1, 1, 1) };
const GOOGLE: Endpoint = Endpoint { name: "Google DNS", host: Ipv4Addr::new(8, 8, 8, 8) };
const QUAD9: Endpoint = Endpoint { name: "Quad9", host: Ipv4Addr::new(9, 9, 9, 9) };

/// An entry of the Target combo box (`NetworkMonitorTargetItem`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    /// The shown name; `None` is "Automatic (recommended)", which the window localizes.
    pub name: Option<&'static str>,
    pub endpoints: &'static [Endpoint],
}

/// `NetworkMonitorViewModel.Targets`; the first is selected.
pub const TARGETS: [Target; 4] = [
    Target { name: None, endpoints: &[CLOUDFLARE, GOOGLE, QUAD9] },
    Target { name: Some("Cloudflare (1.1.1.1)"), endpoints: &[CLOUDFLARE] },
    Target { name: Some("Google DNS (8.8.8.8)"), endpoints: &[GOOGLE] },
    Target { name: Some("Quad9 (9.9.9.9)"), endpoints: &[QUAD9] },
];

/// `NetworkMonitorViewModel.Intervals`: the Check every combo box.
pub const INTERVALS: [(&str, Duration); 5] = [
    ("1 s", Duration::from_secs(1)),
    ("2 s", Duration::from_secs(2)),
    ("5 s", Duration::from_secs(5)),
    ("10 s", Duration::from_secs(10)),
    ("30 s", Duration::from_secs(30)),
];

/// The interval selected when the window opens (2 s).
pub const DEFAULT_INTERVAL: usize = 1;

/// How long one ping waits for its reply.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// How long a failed probe waits before it is tried again, before a disconnect is recorded.
pub const DISCONNECT_CONFIRMATION_DELAY: Duration = Duration::from_secs(1);

/// How long the status dot fades out and back after a ping starts.
pub const PING_ANIMATION: Duration = Duration::from_millis(600);

/// `Environment.NewLine`, between the lines of the log file and of Copy all.
pub use crate::sys::LINE_ENDING;

const MAXIMUM_VISIBLE_EVENTS: usize = 1000;
const MAXIMUM_SAMPLE_AGE: TimeDelta = TimeDelta::hours(24);

/// The Range combo box of the latency chart (`NetworkMonitorViewModel.TimeRanges`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TimeRange {
    #[default]
    Last5Minutes,
    Last15Minutes,
    LastHour,
    Last6Hours,
    /// Every sample of this session (up to 24 hours).
    Session,
}

impl TimeRange {
    pub const ALL: [TimeRange; 5] = [Self::Last5Minutes, Self::Last15Minutes, Self::LastHour, Self::Last6Hours, Self::Session];

    pub fn duration(self) -> Option<TimeDelta> {
        match self {
            Self::Last5Minutes => Some(TimeDelta::minutes(5)),
            Self::Last15Minutes => Some(TimeDelta::minutes(15)),
            Self::LastHour => Some(TimeDelta::hours(1)),
            Self::Last6Hours => Some(TimeDelta::hours(6)),
            Self::Session => None,
        }
    }
}

/// The outcome of one probe (`NetworkMonitorProbeResult`).
#[derive(Clone, Debug, PartialEq)]
pub struct ProbeResult {
    pub timestamp: DateTime<Local>,
    /// The round trip of the fastest reply, or `None` when no endpoint replied.
    pub latency_ms: Option<f64>,
    /// The endpoint that replied, or why none did.
    pub detail: String,
}

impl ProbeResult {
    pub fn success(&self) -> bool {
        self.latency_ms.is_some()
    }
}

/// Why a ping got no reply.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PingError {
    TimedOut,
    Failed(String),
}

/// `NetworkMonitorProbe.ProbeAsync`: pings every endpoint of `target` at the same time and keeps the fastest reply.
/// Blocks for up to `timeout`, so run it off the UI thread.
pub fn probe(target: &Target, timeout: Duration) -> ProbeResult {
    let timestamp = Local::now();
    let results: Vec<(Endpoint, Result<f64, PingError>)> = std::thread::scope(|s| {
        let pings: Vec<_> = target.endpoints.iter().map(|&e| s.spawn(move || (e, crate::sys::ping(e.host, timeout)))).collect();
        pings.into_iter().filter_map(|p| p.join().ok()).collect()
    });
    fastest(timestamp, results)
}

fn fastest(timestamp: DateTime<Local>, results: Vec<(Endpoint, Result<f64, PingError>)>) -> ProbeResult {
    let best = results.iter().filter_map(|(e, r)| r.as_ref().ok().map(|ms| (e, *ms))).min_by(|a, b| a.1.total_cmp(&b.1));
    if let Some((endpoint, ms)) = best {
        return ProbeResult { timestamp, latency_ms: Some(ms), detail: endpoint.name.to_string() };
    }
    let mut errors: Vec<String> = Vec::new();
    for (endpoint, result) in &results {
        let error = match result {
            Ok(_) => continue,
            Err(PingError::TimedOut) => format!("{} timed out.", endpoint.name),
            Err(PingError::Failed(e)) => format!("{}: {e}", endpoint.name),
        };
        if !errors.contains(&error) {
            errors.push(error);
        }
    }
    let detail = if errors.is_empty() { "No endpoint responded.".to_string() } else { errors.join("; ") };
    ProbeResult { timestamp, latency_ms: None, detail }
}

/// A point of the latency history (`NetworkMonitorSample`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub timestamp: DateTime<Local>,
    pub latency_ms: Option<f64>,
}

/// A change of the connection (`NetworkMonitorEvent`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event {
    pub timestamp: DateTime<Local>,
    pub connected: bool,
}

impl Event {
    /// `LogText`: `2026-11-23 09:05:07 - Connected.`, the line written to the log file and copied by Copy all.
    pub fn log_text(&self) -> String {
        format!("{} - {}.", self.timestamp.format("%Y-%m-%d %H:%M:%S"), if self.connected { "Connected" } else { "Disconnected" })
    }
}

/// The status line next to the dot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Status {
    #[default]
    Checking,
    Paused,
    Connected,
    Disconnected,
}

/// The Average latency and Availability cards over the selected range.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Summary {
    pub average_latency_ms: Option<f64>,
    /// Percent of the samples that got a reply.
    pub availability: Option<f64>,
}

/// The latency chart: its time span, its scale and its points (`NetworkMonitorChart.Render`).
#[derive(Clone, Debug, PartialEq)]
pub struct Chart {
    pub start: DateTime<Local>,
    pub end: DateTime<Local>,
    /// The top of the scale: at least 50 ms, rounded up to 25 ms.
    pub max_latency_ms: f64,
    pub points: Vec<ChartPoint>,
}

/// A sample on the chart, as fractions of the plot from its left and from its bottom. A failed sample sits on the
/// bottom, and a line that touches one is drawn in the failure colour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChartPoint {
    pub x: f64,
    pub y: f64,
    pub success: bool,
}

/// The view model's state (`NetworkMonitorViewModel`), without the timer: the window probes, then hands the results
/// here.
#[derive(Default)]
pub struct Monitor {
    samples: VecDeque<Sample>,
    /// Newest first.
    events: VecDeque<Event>,
    connected: Option<bool>,
    status: Status,
}

impl Monitor {
    pub fn status(&self) -> Status {
        self.status
    }

    /// `None` until the first probe finishes.
    pub fn connected(&self) -> Option<bool> {
        self.connected
    }

    pub fn samples(&self) -> &VecDeque<Sample> {
        &self.samples
    }

    /// The events, newest first.
    pub fn events(&self) -> &VecDeque<Event> {
        &self.events
    }

    /// `RunProbeAsync`: keeps the sample and drops those older than 24 hours.
    pub fn add_sample(&mut self, result: &ProbeResult) {
        self.samples.push_back(Sample { timestamp: result.timestamp, latency_ms: result.latency_ms });
        let cutoff = result.timestamp - MAXIMUM_SAMPLE_AGE;
        while self.samples.front().is_some_and(|s| s.timestamp < cutoff) {
            self.samples.pop_front();
        }
    }

    /// `ProbeOnceAsync`: a failure is probed again after [`DISCONNECT_CONFIRMATION_DELAY`] unless the connection is
    /// already down.
    pub fn needs_confirmation(&self, result: &ProbeResult) -> bool {
        !result.success() && self.connected != Some(false)
    }

    /// `UpdateConnectionStateAsync`: updates the state and returns the event to log when it changed.
    pub fn apply(&mut self, result: &ProbeResult) -> Option<Event> {
        let connected = result.success();
        if connected {
            self.status = Status::Connected;
        }
        if self.connected == Some(connected) {
            return None;
        }
        self.connected = Some(connected);
        self.status = if connected { Status::Connected } else { Status::Disconnected };
        let event = Event { timestamp: result.timestamp, connected };
        self.events.push_front(event);
        self.events.truncate(MAXIMUM_VISIBLE_EVENTS);
        Some(event)
    }

    /// `StopMonitoring`: "Paused" only replaces "Checking..." before the first result.
    pub fn pause(&mut self) {
        if self.connected.is_none() {
            self.status = Status::Paused;
        }
    }

    /// Clear log, after the file was emptied.
    pub fn clear_events(&mut self) {
        self.events.clear();
    }

    /// The Disconnects card.
    pub fn disconnects(&self) -> usize {
        self.events.iter().filter(|e| !e.connected).count()
    }

    /// The Current latency card: the latest sample's latency.
    pub fn current_latency(&self) -> Option<f64> {
        self.samples.back().and_then(|s| s.latency_ms)
    }

    /// Copy all: the events oldest first, one log line each.
    pub fn copy_text(&self) -> String {
        let lines: Vec<String> = self.events.iter().rev().map(Event::log_text).collect();
        lines.join(LINE_ENDING).trim_end().to_string()
    }

    fn visible(&self, range: TimeRange, now: DateTime<Local>) -> impl Iterator<Item = &Sample> {
        let cutoff = range.duration().map(|d| now - d);
        self.samples.iter().filter(move |s| cutoff.is_none_or(|c| s.timestamp >= c))
    }

    /// `UpdateAggregateSummary` over the samples of `range` at `now`.
    pub fn summary(&self, range: TimeRange, now: DateTime<Local>) -> Summary {
        let (mut count, mut successes, mut total) = (0usize, 0usize, 0.0);
        for sample in self.visible(range, now) {
            count += 1;
            if let Some(ms) = sample.latency_ms {
                successes += 1;
                total += ms;
            }
        }
        Summary {
            average_latency_ms: (successes > 0).then(|| total / successes as f64),
            availability: (count > 0).then(|| successes as f64 * 100.0 / count as f64),
        }
    }

    /// `NetworkMonitorChart.Render`'s layout at `now`, or `None` when no sample is in range ("No latency samples
    /// yet.").
    pub fn chart(&self, range: TimeRange, now: DateTime<Local>) -> Option<Chart> {
        let mut start = match range.duration() {
            Some(d) => now - d,
            None => self.samples.front().map_or(now - TimeDelta::minutes(1), |s| s.timestamp),
        };
        let visible: Vec<&Sample> = self.samples.iter().filter(|s| s.timestamp >= start && s.timestamp <= now).collect();
        if visible.is_empty() {
            return None;
        }
        let end = now;
        if end - start < TimeDelta::seconds(1) {
            start = end - TimeDelta::minutes(1);
        }
        let observed = visible.iter().filter_map(|s| s.latency_ms).fold(0.0, f64::max);
        let max_latency_ms = f64::max(50.0, (observed / 25.0).ceil() * 25.0);
        let span = (end - start).num_milliseconds() as f64;
        let points = thinned(&visible)
            .into_iter()
            .map(|s| ChartPoint {
                x: ((s.timestamp - start).num_milliseconds() as f64 / span).clamp(0.0, 1.0),
                y: s.latency_ms.map_or(0.0, |ms| (ms / max_latency_ms).clamp(0.0, 1.0)),
                success: s.latency_ms.is_some(),
            })
            .collect();
        Some(Chart { start, end, max_latency_ms, points })
    }
}

/// The most points a chart has: more than it has pixels across.
const MAXIMUM_CHART_POINTS: usize = 2000;

/// The samples a chart of a long time shows: of each few neighbours the slowest, or a failure when there is one.
fn thinned<'a>(samples: &[&'a Sample]) -> Vec<&'a Sample> {
    let group = samples.len().div_ceil(MAXIMUM_CHART_POINTS).max(1);
    let rank = |s: &Sample| s.latency_ms.unwrap_or(f64::INFINITY);
    samples.chunks(group).filter_map(|group| group.iter().copied().max_by(|a, b| rank(a).total_cmp(&rank(b)))).collect()
}

/// `NetworkMonitorEventLog`: the connection events, one line each, in UTF-8 without a byte order mark. With no
/// path (the sandbox, which writes no logs) it does nothing.
pub struct EventLog {
    path: Option<PathBuf>,
}

impl EventLog {
    pub fn new(path: Option<PathBuf>) -> Self {
        Self { path }
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// `AppendAsync`.
    pub fn append(&self, event: &Event) -> std::io::Result<()> {
        let Some(path) = &self.path else { return Ok(()) };
        create_parent(path)?;
        let mut file = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
        file.write_all(format!("{}{}", event.log_text(), LINE_ENDING).as_bytes())
    }

    /// `ClearAsync`: empties the file.
    pub fn clear(&self) -> std::io::Result<()> {
        let Some(path) = &self.path else { return Ok(()) };
        create_parent(path)?;
        std::fs::write(path, b"")
    }

    /// `EnsureFileExists`, before Open log opens it.
    pub fn ensure_exists(&self) -> std::io::Result<()> {
        let Some(path) = &self.path else { return Ok(()) };
        create_parent(path)?;
        std::fs::OpenOptions::new().create(true).append(true).open(path).map(|_| ())
    }
}

fn create_parent(path: &Path) -> std::io::Result<()> {
    match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => std::fs::create_dir_all(dir),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_chart_keeps_its_peaks_and_failures() {
        let start = Local::now();
        let samples: Vec<Sample> = (0..86_400).map(|n| Sample { timestamp: start + TimeDelta::seconds(n), latency_ms: if n == 50_000 { None } else { Some(if n == 30_000 { 900.0 } else { 10.0 }) } }).collect();
        let all: Vec<&Sample> = samples.iter().collect();
        let shown = thinned(&all);
        assert!(shown.len() <= MAXIMUM_CHART_POINTS, "{}", shown.len());
        assert_eq!(shown.iter().filter(|s| s.latency_ms.is_none()).count(), 1);
        assert_eq!(shown.iter().filter(|s| s.latency_ms == Some(900.0)).count(), 1);
        assert!(shown.windows(2).all(|w| w[0].timestamp < w[1].timestamp));
        assert_eq!(thinned(&all[..100]).len(), 100);
    }
    use chrono::TimeZone;

    fn at(seconds: i64) -> DateTime<Local> {
        Local.with_ymd_and_hms(2026, 11, 23, 9, 0, 0).unwrap() + TimeDelta::seconds(seconds)
    }

    fn result(seconds: i64, latency: Option<f64>) -> ProbeResult {
        ProbeResult { timestamp: at(seconds), latency_ms: latency, detail: String::new() }
    }

    /// The window's loop: add the sample, confirm a failure once, then apply.
    fn run(monitor: &mut Monitor, first: ProbeResult, retry: ProbeResult) -> Option<Event> {
        monitor.add_sample(&first);
        let result = if monitor.needs_confirmation(&first) {
            monitor.add_sample(&retry);
            retry
        } else {
            first
        };
        monitor.apply(&result)
    }

    #[test]
    fn records_a_change_of_connection_once() {
        let mut m = Monitor::default();
        assert_eq!(m.status(), Status::Checking);
        assert_eq!(run(&mut m, result(0, Some(12.0)), result(1, None)), Some(Event { timestamp: at(0), connected: true }));
        assert_eq!(m.status(), Status::Connected);
        assert_eq!(run(&mut m, result(2, Some(14.0)), result(3, None)), None);

        // A failure followed by a reply on the retry is not a disconnect, but both are samples.
        assert_eq!(run(&mut m, result(4, None), result(5, Some(20.0))), None);
        assert_eq!(m.samples().len(), 4);
        assert_eq!(m.disconnects(), 0);

        // Two failures in a row are.
        assert_eq!(run(&mut m, result(6, None), result(7, None)), Some(Event { timestamp: at(7), connected: false }));
        assert_eq!(m.status(), Status::Disconnected);
        assert_eq!(m.connected(), Some(false));
        // While down, a failure is not retried.
        assert!(!m.needs_confirmation(&result(8, None)));
        assert_eq!(run(&mut m, result(8, None), result(9, Some(1.0))), None);
        assert_eq!(m.disconnects(), 1);
        assert_eq!(m.current_latency(), None);

        assert_eq!(run(&mut m, result(10, Some(9.0)), result(11, None)), Some(Event { timestamp: at(10), connected: true }));
        assert_eq!(m.events().len(), 3);
        assert!(m.events()[0].connected && !m.events()[1].connected);
        assert_eq!(m.current_latency(), Some(9.0));
    }

    #[test]
    fn pause_shows_paused_only_before_the_first_result() {
        let mut m = Monitor::default();
        m.pause();
        assert_eq!(m.status(), Status::Paused);
        m.apply(&result(0, None));
        m.pause();
        assert_eq!(m.status(), Status::Disconnected);
    }

    #[test]
    fn keeps_the_newest_thousand_events_and_a_day_of_samples() {
        let mut m = Monitor::default();
        for i in 0..1005 {
            m.apply(&result(i, if i % 2 == 0 { Some(1.0) } else { None }));
        }
        assert_eq!(m.events().len(), 1000);
        assert_eq!(m.events()[0].timestamp, at(1004));

        let mut m = Monitor::default();
        m.add_sample(&result(0, Some(1.0)));
        m.add_sample(&result(60, Some(1.0)));
        m.add_sample(&result(24 * 3600 + 30, Some(1.0)));
        assert_eq!(m.samples().len(), 2);
        assert_eq!(m.samples()[0].timestamp, at(60));
    }

    #[test]
    fn summarises_the_selected_range() {
        let mut m = Monitor::default();
        assert_eq!(m.summary(TimeRange::Session, at(0)), Summary::default());
        m.add_sample(&result(0, Some(100.0)));
        m.add_sample(&result(400, Some(10.0)));
        m.add_sample(&result(410, None));
        m.add_sample(&result(420, Some(20.0)));
        let s = m.summary(TimeRange::Session, at(420));
        assert_eq!(s.average_latency_ms, Some(130.0 / 3.0));
        assert_eq!(s.availability, Some(75.0));
        // The first sample is more than 5 minutes old.
        let s = m.summary(TimeRange::Last5Minutes, at(420));
        assert_eq!(s.average_latency_ms, Some(15.0));
        assert!((s.availability.unwrap() - 200.0 / 3.0).abs() < 1e-9);
        // Only failures: no average.
        let mut m = Monitor::default();
        m.add_sample(&result(0, None));
        assert_eq!(m.summary(TimeRange::Session, at(0)), Summary { average_latency_ms: None, availability: Some(0.0) });
    }

    #[test]
    fn lays_out_the_chart() {
        let mut m = Monitor::default();
        assert_eq!(m.chart(TimeRange::Last5Minutes, at(0)), None);
        m.add_sample(&result(0, Some(30.0)));
        // One sample in Session: the span is stretched to a minute ending now.
        let c = m.chart(TimeRange::Session, at(0)).unwrap();
        assert_eq!(c.start, at(-60));
        assert_eq!(c.max_latency_ms, 50.0);
        assert_eq!(c.points, vec![ChartPoint { x: 1.0, y: 0.6, success: true }]);

        m.add_sample(&result(60, Some(51.0)));
        m.add_sample(&result(120, None));
        let c = m.chart(TimeRange::Session, at(120)).unwrap();
        assert_eq!((c.start, c.end, c.max_latency_ms), (at(0), at(120), 75.0));
        assert_eq!(c.points[1], ChartPoint { x: 0.5, y: 51.0 / 75.0, success: true });
        assert_eq!(c.points[2], ChartPoint { x: 1.0, y: 0.0, success: false });

        // Last 5 minutes starts 5 minutes before now; samples after now are left out.
        let c = m.chart(TimeRange::Last5Minutes, at(60)).unwrap();
        assert_eq!(c.start, at(-240));
        assert_eq!(c.points.len(), 2);
        assert_eq!(c.points[0].x, 0.8);
    }

    #[test]
    fn picks_the_fastest_reply() {
        let r = fastest(at(0), vec![(CLOUDFLARE, Ok(20.0)), (GOOGLE, Ok(8.0)), (QUAD9, Err(PingError::TimedOut))]);
        assert_eq!((r.latency_ms, r.detail.as_str()), (Some(8.0), "Google DNS"));
        let r = fastest(
            at(0),
            vec![(CLOUDFLARE, Err(PingError::TimedOut)), (GOOGLE, Err(PingError::Failed("unreachable".into()))), (QUAD9, Err(PingError::TimedOut))],
        );
        assert_eq!(r.latency_ms, None);
        assert_eq!(r.detail, "Cloudflare timed out.; Google DNS: unreachable; Quad9 timed out.");
        assert_eq!(fastest(at(0), vec![]).detail, "No endpoint responded.");
    }

    #[test]
    fn writes_and_clears_the_log() {
        let dir = std::env::temp_dir().join(format!("sharex-network-monitor-{}", std::process::id()));
        let path = dir.join("Logs").join("NetworkMonitor.log");
        let log = EventLog::new(Some(path.clone()));
        log.append(&Event { timestamp: at(0), connected: true }).unwrap();
        log.append(&Event { timestamp: at(65), connected: false }).unwrap();
        let nl = LINE_ENDING;
        assert_eq!(std::fs::read_to_string(&path).unwrap(), format!("2026-11-23 09:00:00 - Connected.{nl}2026-11-23 09:01:05 - Disconnected.{nl}"));
        log.clear().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"");
        log.ensure_exists().unwrap();
        assert!(path.exists());
        let _ = std::fs::remove_dir_all(&dir);

        let none = EventLog::new(None);
        assert!(none.append(&Event { timestamp: at(0), connected: true }).is_ok() && none.path().is_none());
    }

    #[test]
    fn copies_the_events_oldest_first() {
        let mut m = Monitor::default();
        m.apply(&result(0, Some(1.0)));
        m.apply(&result(5, None));
        assert_eq!(m.copy_text(), format!("2026-11-23 09:00:00 - Connected.{LINE_ENDING}2026-11-23 09:00:05 - Disconnected."));
    }

    /// Needs ICMP to the loopback address, which some sandboxes and containers block.
    #[test]
    #[ignore]
    fn pings_the_loopback_address() {
        let ms = crate::sys::ping(Ipv4Addr::LOCALHOST, PROBE_TIMEOUT).unwrap();
        assert!((0.0..2000.0).contains(&ms));
    }
}
