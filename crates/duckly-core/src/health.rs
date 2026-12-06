//! Provider health and the circuit breaker (per provider and resource).

use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};

use duckly_model::{FailureKind, ResourceKind};
use duckly_protocol::{HealthState, HealthView};

use crate::BreakerConfig;

/// Whether requests may go through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BreakerState {
    /// Normal operation.
    Closed,
    /// Resting: no requests until `until`.
    Open {
        /// End of the rest period.
        until: Instant,
        /// Length of this rest period (doubled after a failed probe).
        cooldown: Duration,
    },
    /// One probe request decides whether to close again.
    HalfOpen {
        /// The probe is out.
        probing: bool,
        /// Rest period used if the probe fails (it will be doubled).
        cooldown: Duration,
    },
}

/// Result of one finished call, as the breaker sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallResult {
    /// The provider delivered (items or empty).
    Success,
    /// The provider's fault (network, timeout, 5xx, bad payload, too large).
    Failure,
    /// Not the provider's fault (4xx, cancelled, invalid request): not counted.
    Neutral,
}

impl CallResult {
    /// Classifies a failure kind.
    pub fn from_failure(kind: &FailureKind) -> Self {
        if kind.counts_against_health() {
            Self::Failure
        } else {
            Self::Neutral
        }
    }
}

/// Circuit breaker of one provider resource.
#[derive(Debug, Clone)]
pub struct Breaker {
    state: BreakerState,
    window: VecDeque<bool>,
    consecutive_failures: u32,
}

impl Default for Breaker {
    fn default() -> Self {
        Self {
            state: BreakerState::Closed,
            window: VecDeque::new(),
            consecutive_failures: 0,
        }
    }
}

fn later(now: Instant, by: Duration) -> Instant {
    now.checked_add(by).unwrap_or(now)
}

impl Breaker {
    /// Current state.
    pub fn state(&self) -> BreakerState {
        self.state
    }

    /// May a request go out now? In half-open state only one probe is let through.
    pub fn allow(&mut self, now: Instant) -> bool {
        match self.state {
            BreakerState::Closed => true,
            BreakerState::Open { until, cooldown } => {
                if now >= until {
                    self.state = BreakerState::HalfOpen {
                        probing: true,
                        cooldown,
                    };
                    true
                } else {
                    false
                }
            }
            BreakerState::HalfOpen { probing, cooldown } => {
                if probing {
                    false
                } else {
                    self.state = BreakerState::HalfOpen {
                        probing: true,
                        cooldown,
                    };
                    true
                }
            }
        }
    }

    /// The probe was cancelled or did not count: let the next request probe instead.
    pub fn abandon(&mut self) {
        if let BreakerState::HalfOpen { cooldown, .. } = self.state {
            self.state = BreakerState::HalfOpen {
                probing: false,
                cooldown,
            };
        }
    }

    /// Records a finished call.
    pub fn record(&mut self, result: CallResult, now: Instant, cfg: &BreakerConfig) {
        match (self.state, result) {
            (_, CallResult::Neutral) => self.abandon(),
            (BreakerState::HalfOpen { .. }, CallResult::Success) => {
                self.state = BreakerState::Closed;
                self.window.clear();
                self.consecutive_failures = 0;
            }
            (BreakerState::HalfOpen { cooldown, .. }, CallResult::Failure) => {
                let next = cooldown.saturating_mul(2).min(cfg.max_cooldown);
                self.state = BreakerState::Open {
                    until: later(now, next),
                    cooldown: next,
                };
            }
            // A late answer while resting does not change anything.
            (BreakerState::Open { .. }, _) => {}
            (BreakerState::Closed, result) => {
                let failed = result == CallResult::Failure;
                self.window.push_back(failed);
                while self.window.len() > cfg.window {
                    self.window.pop_front();
                }
                self.consecutive_failures = if failed {
                    self.consecutive_failures.saturating_add(1)
                } else {
                    0
                };
                if self.should_open(cfg) {
                    self.state = BreakerState::Open {
                        until: later(now, cfg.cooldown),
                        cooldown: cfg.cooldown,
                    };
                }
            }
        }
    }

    fn should_open(&self, cfg: &BreakerConfig) -> bool {
        if self.consecutive_failures >= cfg.consecutive {
            return true;
        }
        let total = self.window.len();
        let failures = self.window.iter().filter(|failed| **failed).count();
        total >= cfg.min_samples
            && failures.saturating_mul(100) >= cfg.failure_percent.saturating_mul(total)
    }
}

/// Health of one provider: a breaker per resource plus shared numbers.
#[derive(Debug, Clone, Default)]
pub struct Health {
    breakers: BTreeMap<ResourceKind, Breaker>,
    recent: VecDeque<bool>,
    latency_ewma: Option<Duration>,
    last_failure: Option<FailureKind>,
}

impl Health {
    /// May a request for `resource` go out now?
    pub fn allow(&mut self, resource: &ResourceKind, now: Instant) -> bool {
        self.breakers
            .entry(resource.clone())
            .or_default()
            .allow(now)
    }

    /// A request for `resource` was dropped before it answered.
    pub fn abandon(&mut self, resource: &ResourceKind) {
        if let Some(breaker) = self.breakers.get_mut(resource) {
            breaker.abandon();
        }
    }

    /// Breaker state for one resource.
    pub fn breaker(&self, resource: &ResourceKind) -> BreakerState {
        self.breakers
            .get(resource)
            .map_or(BreakerState::Closed, Breaker::state)
    }

    /// Records a finished call.
    pub fn record(
        &mut self,
        resource: &ResourceKind,
        result: CallResult,
        elapsed: Option<Duration>,
        failure: Option<&FailureKind>,
        now: Instant,
        cfg: &BreakerConfig,
    ) {
        self.breakers
            .entry(resource.clone())
            .or_default()
            .record(result, now, cfg);
        match result {
            CallResult::Neutral => return,
            CallResult::Success => {
                if let Some(elapsed) = elapsed {
                    // Exponentially weighted: 3/4 old, 1/4 new.
                    let next = match self.latency_ewma {
                        Some(old) => old.saturating_mul(3).saturating_add(elapsed) / 4,
                        None => elapsed,
                    };
                    self.latency_ewma = Some(next);
                }
            }
            CallResult::Failure => self.last_failure = failure.cloned(),
        }
        self.recent.push_back(result == CallResult::Success);
        while self.recent.len() > cfg.window {
            self.recent.pop_front();
        }
    }

    /// Summary for the addons view.
    pub fn view(&self, now: Instant) -> HealthView {
        let total = self.recent.len();
        let ok = self.recent.iter().filter(|ok| **ok).count();
        // No calls yet counts as 100 %.
        let success_percent = ok
            .saturating_mul(100)
            .checked_div(total)
            .map_or(100, |p| u8::try_from(p).unwrap_or(100));
        let any_open = self
            .breakers
            .values()
            .any(|b| matches!(b.state(), BreakerState::Open { until, .. } if now < until));
        let any_half = self
            .breakers
            .values()
            .any(|b| !matches!(b.state(), BreakerState::Closed));
        let state = if any_open {
            HealthState::Down
        } else if any_half || success_percent < 80 {
            HealthState::Degraded
        } else {
            HealthState::Healthy
        };
        HealthView {
            state,
            success_percent,
            latency: self.latency_ewma.unwrap_or_default(),
            last_failure: self.last_failure.clone(),
        }
    }
}
