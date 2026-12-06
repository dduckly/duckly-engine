//! Diagnostics: the last calls per provider, and a human-readable `explain`.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::Duration;

use duckly_model::ProviderId;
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
