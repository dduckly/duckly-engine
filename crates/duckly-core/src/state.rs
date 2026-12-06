//! Everything the reducer knows. Plain data, no I/O.

use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

use duckly_model::{
    FailureKind, MediaPreview, NotEligibleReason, ProviderDescriptor, ProviderId, QueryId,
    RequestId,
};
use duckly_protocol::QueryKind;

use crate::Scheduler;

/// Tunable numbers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// How long one provider request may take.
    pub request_timeout: Duration,
    /// How many requests may run at once per provider.
    pub max_per_provider: usize,
    /// How long a search waits for slow providers.
    pub search_deadline: Duration,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            request_timeout: Duration::from_secs(8),
            max_per_provider: 4,
            search_deadline: Duration::from_secs(8),
        }
    }
}

/// One installed provider.
#[derive(Debug, Clone)]
pub struct ProviderEntry {
    /// What it can do.
    pub descriptor: ProviderDescriptor,
    /// Switched off by the user.
    pub enabled: bool,
}

/// One unit of work inside a query: a provider, and which of its catalogs.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Target {
    /// The provider.
    pub provider: ProviderId,
    /// `type/catalog_id`, or `*` when the provider as a whole was skipped.
    pub catalog: String,
}

impl Target {
    /// A target standing for the whole provider.
    pub fn whole(provider: &ProviderId) -> Self {
        Self {
            provider: provider.clone(),
            catalog: "*".to_string(),
        }
    }
}

/// What happened with one target. Empty, Failed and Skipped are different things.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// Asked, no answer yet.
    Pending,
    /// Answered with items.
    Results(Vec<MediaPreview>),
    /// Answered, but with nothing.
    Empty,
    /// Did not answer.
    Failed(FailureKind),
    /// Never asked.
    Skipped(NotEligibleReason),
}

/// A live query.
#[derive(Debug, Clone)]
pub struct Query {
    /// What it asks for.
    pub kind: QueryKind,
    /// One outcome per target, sorted so output is stable.
    pub targets: BTreeMap<Target, Outcome>,
    /// When the query stops waiting. `None` once nothing is pending.
    pub deadline: Option<Instant>,
}

impl Query {
    /// How many targets still wait for an answer.
    pub fn pending(&self) -> usize {
        self.targets
            .values()
            .filter(|o| matches!(o, Outcome::Pending))
            .count()
    }
}

/// A request that was sent and not answered yet.
#[derive(Debug, Clone)]
pub struct Inflight {
    /// Which query it belongs to.
    pub query: QueryId,
    /// Which target it answers.
    pub target: Target,
}

/// The whole state of the core.
#[derive(Debug, Clone, Default)]
pub struct State {
    /// Bumped once per `update` call.
    pub revision: u64,
    /// Last handed-out request number.
    pub next_req: u64,
    /// Installed providers, sorted by id.
    pub providers: BTreeMap<ProviderId, ProviderEntry>,
    /// Live queries.
    pub queries: BTreeMap<QueryId, Query>,
    /// Sent or queued requests. A response whose id is missing here is stale and gets dropped.
    pub inflight: HashMap<RequestId, Inflight>,
    /// Per-provider concurrency limit.
    pub sched: Scheduler,
    /// Tunable numbers.
    pub cfg: Config,
}

impl State {
    /// Adds an enabled provider. Temporary: the install flow (step 5.8) replaces it.
    pub fn add_provider(&mut self, descriptor: ProviderDescriptor) {
        self.providers.insert(
            descriptor.id.clone(),
            ProviderEntry {
                descriptor,
                enabled: true,
            },
        );
    }

    pub(crate) fn alloc_req(&mut self) -> RequestId {
        self.next_req = self.next_req.wrapping_add(1);
        RequestId(self.next_req)
    }
}
