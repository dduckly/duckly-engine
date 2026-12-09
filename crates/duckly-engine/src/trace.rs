//! Diagnostics: the last calls per provider, and a human-readable `explain`.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::Duration;

use duckly_model::{DownloadInfo, ProviderId};
use duckly_ports::{TraceEvent, TraceSink};
use duckly_protocol::{AddonOutcome, SkipReason, TargetOutcome, View};

/// Keeps the last `capacity` events of every provider.
pub struct RingTrace {
    capacity: usize,
    events: Mutex<HashMap<ProviderId, VecDeque<TraceEvent>>>,
}

impl RingTrace {
    /// A buffer of `capacity` events per provider.
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            events: Mutex::new(HashMap::new()),
        }
    }

    /// Recent events of one provider, oldest first.
    pub fn recent(&self, provider: &ProviderId) -> Vec<TraceEvent> {
        self.events
            .lock()
            .ok()
            .and_then(|events| events.get(provider).map(|q| q.iter().cloned().collect()))
            .unwrap_or_default()
    }
}

impl TraceSink for RingTrace {
    fn record(&self, event: TraceEvent) {
        let Ok(mut events) = self.events.lock() else {
            return;
        };
        let queue = events.entry(event.provider.clone()).or_default();
        queue.push_back(event);
        while queue.len() > self.capacity {
            queue.pop_front();
        }
    }
}

fn ms(d: Duration) -> String {
    if d >= Duration::from_secs(1) {
        format!("{:.1} s", d.as_secs_f64())
    } else {
        format!("{} ms", d.as_millis())
    }
}

fn describe(outcome: &AddonOutcome) -> (String, String) {
    match outcome {
        AddonOutcome::Pending => ("waiting".to_string(), String::new()),
        AddonOutcome::Ok { count: 1, elapsed } => ("1 result".to_string(), ms(*elapsed)),
        AddonOutcome::Ok { count, elapsed } => (format!("{count} results"), ms(*elapsed)),
        AddonOutcome::Empty { elapsed } => ("nothing found".to_string(), ms(*elapsed)),
        AddonOutcome::Failed { kind, elapsed } => {
            let text = match kind {
                duckly_model::FailureKind::Timeout { phase } => format!("timeout ({phase:?})"),
                duckly_model::FailureKind::HttpStatus(code) => format!("http {code}"),
                duckly_model::FailureKind::Cancelled => "cancelled".to_string(),
                other => format!("failed: {other:?}"),
            };
            (text, elapsed.map(ms).unwrap_or_default())
        }
        AddonOutcome::Skipped(SkipReason::CircuitOpen) => {
            ("skipped: resting after failures".to_string(), String::new())
        }
        AddonOutcome::Skipped(SkipReason::Disabled) => ("disabled".to_string(), String::new()),
        AddonOutcome::Skipped(SkipReason::NotEligible(r)) => {
            (format!("not eligible: {r:?}"), String::new())
        }
        other => (format!("{other:?}"), String::new()),
    }
}

/// A per-provider breakdown of a view, with the last traced call of each provider.
pub fn explain(view: &View, trace: &RingTrace) -> String {
    let (title, outcomes): (String, &[TargetOutcome]) = match view {
        View::Search(v) => (format!("Search \"{}\"", v.query), &v.outcomes),
        View::Meta(v) => ("Details".to_string(), &v.outcomes),
        View::Streams(v) => (format!("Streams ({} playable)", v.items.len()), &v.outcomes),
        View::Subtitles(v) => (format!("Subtitles ({})", v.items.len()), &v.outcomes),
        _ => return "nothing to explain for this view".to_string(),
    };
    let mut lines = vec![title];
    for o in outcomes {
        let (text, time) = describe(&o.outcome);
        let mut line = format!(
            "  {:<18} {:<12} {:<32} {time}",
            o.provider.as_str(),
            o.target,
            text
        );
        // For failures, the provider's last call of the same resource tells more.
        if matches!(o.outcome, AddonOutcome::Failed { .. }) {
            let resource = if o.target.contains('/') {
                "catalog"
            } else {
                o.target.as_str()
            };
            let last = trace
                .recent(&o.provider)
                .into_iter()
                .rev()
                .find(|e| e.resource == resource);
            if let Some(last) = last {
                line.push_str(&format!(
                    "  [last {} call: {}]",
                    last.resource, last.outcome
                ));
            }
        }
        lines.push(line.trim_end().to_string());
    }
    lines.join("\n")
}

/// Bytes as "1.5 GiB".
pub fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    match unit {
        0 => format!("{bytes} B"),
        _ => format!("{value:.1} {}", UNITS.get(unit).unwrap_or(&"B")),
    }
}

fn state_of(d: &DownloadInfo) -> String {
    let a = &d.activity;
    if let Some(error) = &a.error {
        format!("failed: {error}")
    } else if a.starting {
        "starting (checking the files)".to_string()
    } else if d.seeding {
        "complete, seeding".to_string()
    } else if d.complete {
        "complete".to_string()
    } else if d.paused {
        "paused".to_string()
    } else if a.peers == 0 {
        "looking for peers".to_string()
    } else {
        "downloading".to_string()
    }
}

/// What the torrents behind a playback are doing: state, progress, peers, speeds and
/// where the player reads.
pub fn explain_downloads(items: &[DownloadInfo]) -> String {
    if items.is_empty() {
        return "nothing is downloading for this playback (direct streams have no download)"
            .to_string();
    }
    let mut lines = Vec::new();
    for d in items {
        let a = &d.activity;
        let name = d
            .title
            .as_deref()
            .or(d.name.as_deref())
            .unwrap_or(d.id.as_str());
        lines.push(format!("Download \"{name}\" ({})", d.id));
        lines.push(format!("  {:<10} {}", "state", state_of(d)));
        let percent = (d.downloaded.saturating_mul(100))
            .checked_div(d.size)
            .unwrap_or(0);
        lines.push(format!(
            "  {:<10} {} of {} ({percent}%)",
            "progress",
            human_bytes(d.downloaded),
            human_bytes(d.size)
        ));
        lines.push(format!(
            "  {:<10} {} connected, {} known",
            "peers", a.peers, a.peers_known
        ));
        lines.push(format!(
            "  {:<10} down {}/s, up {}/s",
            "speed",
            human_bytes(a.down_rate),
            human_bytes(a.up_rate)
        ));
        if let Some(at) = a.read_at {
            lines.push(format!("  {:<10} {}", "player at", human_bytes(at)));
        }
        lines.push(format!(
            "  {:<10} {}",
            "kept",
            if d.kept { "yes" } else { "no (cache)" }
        ));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use duckly_model::DownloadActivity;

    fn item() -> DownloadInfo {
        DownloadInfo {
            id: "abc".to_string(),
            title: Some("Film".to_string()),
            name: Some("Film.2020.1080p".to_string()),
            size: 2 * 1024 * 1024 * 1024,
            downloaded: 512 * 1024 * 1024,
            uploaded: 0,
            complete: false,
            kept: false,
            seeding: false,
            paused: false,
            watching: true,
            activity: DownloadActivity {
                peers: 5,
                peers_known: 40,
                down_rate: 3 * 1024 * 1024 / 2,
                up_rate: 1000,
                read_at: Some(300 * 1024 * 1024),
                ..DownloadActivity::default()
            },
            video: None,
        }
    }

    #[test]
    fn a_playing_torrent_shows_progress_peers_speed_and_position() {
        let text = explain_downloads(&[item()]);
        assert_eq!(
            text,
            [
                "Download \"Film\" (abc)",
                "  state      downloading",
                "  progress   512.0 MiB of 2.0 GiB (25%)",
                "  peers      5 connected, 40 known",
                "  speed      down 1.5 MiB/s, up 1000 B/s",
                "  player at  300.0 MiB",
                "  kept       no (cache)",
            ]
            .join("\n")
        );
    }

    #[test]
    fn the_state_line_names_what_is_going_on() {
        let mut d = item();
        d.activity.peers = 0;
        assert!(explain_downloads(&[d.clone()]).contains("looking for peers"));
        d.activity.starting = true;
        assert!(explain_downloads(&[d.clone()]).contains("starting"));
        d.activity.error = Some("disk full".to_string());
        assert!(explain_downloads(&[d.clone()]).contains("failed: disk full"));
        let mut done = item();
        done.complete = true;
        done.kept = true;
        done.seeding = true;
        let text = explain_downloads(&[done]);
        assert!(text.contains("complete, seeding") && text.contains("kept       yes"));
    }

    #[test]
    fn a_direct_stream_has_nothing_to_explain() {
        assert!(explain_downloads(&[]).contains("nothing is downloading"));
    }

    #[test]
    fn bytes_read_like_a_file_manager() {
        assert_eq!(human_bytes(0), "0 B");
        assert_eq!(human_bytes(1023), "1023 B");
        assert_eq!(human_bytes(1536), "1.5 KiB");
        assert_eq!(
            human_bytes(10 * 1024 * 1024 * 1024 * 1024 * 1024),
            "10240.0 TiB"
        );
    }
}
