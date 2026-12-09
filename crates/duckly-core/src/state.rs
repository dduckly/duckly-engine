//! Everything the reducer knows. Plain data, no I/O.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::time::Instant;

use duckly_model::{
    ContentType, Extras, MediaDetails, MediaPreview, MediaRef, ProviderDescriptor, ProviderId,
    QueryId, RequestId, ResourceKind, StreamCandidate, SubtitleCandidate, Url, VideoRef,
};
use duckly_ports::{Progress, StreamMemory};
use duckly_protocol::{AddonOutcome, QueryKind, SkipReason};

use crate::{Config, Health, Scheduler};

/// One installed provider.
#[derive(Debug, Clone)]
pub struct ProviderEntry {
    /// What it can do.
    pub descriptor: ProviderDescriptor,
    /// Manifest URL (a secret).
    pub transport_url: String,
    /// Switched on by the user.
    pub enabled: bool,
    /// Priority, 0 is first.
    pub position: u32,
    /// Resources it may receive; `None` is all.
    pub scopes: Option<Vec<ResourceKind>>,
}

impl ProviderEntry {
    /// Why it must not be asked for `resource`, if anything.
    pub fn gate(&self, resource: &ResourceKind) -> Option<SkipReason> {
        if !self.enabled {
            return Some(SkipReason::Disabled);
        }
        match &self.scopes {
            Some(allowed) if !allowed.contains(resource) => Some(SkipReason::Policy),
            _ => None,
        }
    }
}

/// Why a manifest is being fetched.
#[derive(Debug, Clone)]
pub enum ProbePurpose {
    /// The user wants to install it.
    Install {
        /// Manifest URL (a secret).
        url: Url,
        /// Runs on the user's machine or LAN.
        local: bool,
    },
    /// Periodic or manual refresh of an installed provider.
    Refresh(ProviderId),
}

/// One unit of work inside a query: a provider, and which part of it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Target {
    /// The provider.
    pub provider: ProviderId,
    /// `type/catalog_id` for catalogs, the resource name otherwise, `*` for the whole provider.
    pub key: String,
}

impl Target {
    /// A target standing for the whole provider.
    pub fn whole(provider: &ProviderId) -> Self {
        Self::new(provider, "*")
    }

    /// A target with a key.
    pub fn new(provider: &ProviderId, key: impl Into<String>) -> Self {
        Self {
            provider: provider.clone(),
            key: key.into(),
        }
    }
}

/// One catalog row (a shelf on the home screen, or a single shelf query).
#[derive(Debug, Clone)]
pub struct Shelf {
    /// Row title.
    pub title: String,
    /// Catalog type.
    pub content_type: ContentType,
    /// Catalog id.
    pub catalog_id: String,
    /// Extras without `skip`.
    pub extras: Extras,
    /// Items loaded so far.
    pub items: Vec<MediaPreview>,
    /// Offset of the next page; `None` at the end.
    pub next_skip: Option<u32>,
    /// The first page arrived.
    pub loaded: bool,
    /// A `LoadMore` is in flight.
    pub loading_more: bool,
}

/// Per-kind data of a live query.
#[derive(Debug, Clone)]
pub enum QueryData {
    /// Provider list; computed from `State::providers`.
    Addons,
    /// One shelf per target, in display order.
    Home {
        /// Shelves by target.
        shelves: BTreeMap<Target, Shelf>,
        /// Display order.
        order: Vec<Target>,
    },
    /// A single shelf.
    Shelf {
        /// Its target.
        target: Target,
        /// The shelf.
        shelf: Shelf,
    },
    /// Search results per target.
    Search {
        /// What was searched.
        text: String,
        /// Results by target.
        results: BTreeMap<Target, Vec<MediaPreview>>,
    },
    /// Details, asked from one provider at a time (with hedging).
    Meta {
        /// The item.
        media: MediaRef,
        /// Providers not asked yet, best first.
        queue: VecDeque<ProviderId>,
        /// Number of the current attempt (names the hedge timer).
        attempt: u32,
        /// The winner's answer.
        details: Option<Box<MediaDetails>>,
    },
    /// Streams from every target.
    Streams {
        /// The video.
        video: VideoRef,
        /// Everything received so far.
        candidates: Vec<StreamCandidate>,
    },
    /// Subtitles from every target.
    Subtitles {
        /// The video.
        video: VideoRef,
        /// Everything received so far.
        items: Vec<SubtitleCandidate>,
    },
    /// Continue watching; computed from `State::progress`.
    Continue,
    /// The user's preferences; computed from `State::cfg`.
    Preferences,
    /// Saved titles; computed from `State::library`.
    Library,
}

/// A live query.
#[derive(Debug, Clone)]
pub struct Query {
    /// What it asks for.
    pub kind: QueryKind,
    /// One outcome per target, sorted so output is stable.
    pub targets: BTreeMap<Target, AddonOutcome>,
    /// When the query stops waiting. `None` when nothing is pending or there is no deadline.
    pub deadline: Option<Instant>,
    /// Per-kind data.
    pub data: QueryData,
}

impl Query {
    /// Creates a query with no targets yet.
    pub fn new(kind: QueryKind, data: QueryData) -> Self {
        Self {
            kind,
            targets: BTreeMap::new(),
            deadline: None,
            data,
        }
    }

    /// How many targets still wait for an answer.
    pub fn pending(&self) -> usize {
        self.targets.values().filter(|o| o.is_pending()).count()
    }
}

/// A sent or queued provider request.
#[derive(Debug, Clone)]
pub struct Inflight {
    /// Which query it belongs to.
    pub query: QueryId,
    /// Which target it answers.
    pub target: Target,
    /// Which resource, for the breaker.
    pub resource: ResourceKind,
}

/// An install waiting for `ConfirmInstall`.
#[derive(Debug, Clone)]
pub struct PendingInstall {
    /// What will be installed.
    pub descriptor: ProviderDescriptor,
    /// Manifest URL (a secret).
    pub url: Url,
    /// After this, the preview can no longer be confirmed.
    pub expires: Instant,
    /// Problems that block it.
    pub errors: Vec<String>,
}

impl PendingInstall {
    /// Whether the user marked it as local.
    pub fn local(&self) -> bool {
        self.descriptor.flags.is_local
    }
}

/// A playback waiting for its resolver.
#[derive(Debug, Clone)]
pub struct PendingPlay {
    /// The video.
    pub video: VideoRef,
    /// The chosen stream.
    pub stream: StreamCandidate,
    /// Title to show.
    pub title: String,
    /// Remember the stream and save progress (false for a download whose video is not
    /// known).
    pub record: bool,
}

/// What is playing now.
#[derive(Debug, Clone)]
pub struct Playing {
    /// The video.
    pub video: VideoRef,
    /// When progress was last saved.
    pub last_saved: Option<Instant>,
    /// Gateway session serving this playback, closed when it ends.
    pub gateway: Option<String>,
    /// Save progress for it.
    pub record: bool,
}

/// The whole state of the core.
#[derive(Debug, Clone, Default)]
pub struct State {
    /// Bumped once per `update` call.
    pub revision: u64,
    /// Last handed-out request number.
    pub next_req: u64,
    /// Last handed-out install preview number.
    pub next_preview: u64,
    /// Tunable numbers and preferences.
    pub cfg: Config,
    /// Installed providers, by id.
    pub providers: BTreeMap<ProviderId, ProviderEntry>,
    /// Health per provider.
    pub health: BTreeMap<ProviderId, Health>,
    /// Live queries.
    pub queries: BTreeMap<QueryId, Query>,
    /// Provider requests sent or queued. A response missing here is stale and gets dropped.
    pub inflight: HashMap<RequestId, Inflight>,
    /// Per-provider concurrency limit.
    pub sched: Scheduler,
    /// Manifest probes waiting for `Msg::Probed`.
    pub probes: HashMap<RequestId, ProbePurpose>,
    /// Install previews waiting for confirmation.
    pub previews: BTreeMap<u64, PendingInstall>,
    /// Playbacks waiting for `Msg::Resolved`.
    pub resolves: HashMap<RequestId, PendingPlay>,
    /// Download playbacks waiting for `Msg::DownloadOpened`.
    pub opening: BTreeSet<RequestId>,
    /// What is playing now.
    pub playing: Option<Playing>,
    /// Watch progress per video.
    pub progress: BTreeMap<VideoRef, Progress>,
    /// Saved titles, most recently added first.
    pub library: Vec<duckly_model::LibraryItem>,
    /// Order of continue watching: a higher number was watched more recently.
    pub recency: BTreeMap<VideoRef, u64>,
    /// Last handed-out recency number.
    pub next_recency: u64,
    /// Streams that played, latest last.
    pub memory: Vec<StreamMemory>,
    /// When manifests are fetched again; `None` while nothing is installed.
    pub refresh_at: Option<Instant>,
    /// Queries changed by the last `update` call (so only their views are rebuilt).
    pub touched: BTreeSet<QueryId>,
    /// The set of usable providers changed during this `update`; live home queries are
    /// planned again before it returns.
    pub providers_changed: bool,
}

impl State {
    /// A fresh state with the given configuration.
    pub fn new(cfg: Config) -> Self {
        Self {
            cfg,
            ..Self::default()
        }
    }

    /// Adds an enabled provider at the end of the priority list (for tests and demos;
    /// real installs go through `InstallAddon` / `ConfirmInstall`).
    pub fn add_provider(&mut self, descriptor: ProviderDescriptor, transport_url: &str) {
        let position = u32::try_from(self.providers.len()).unwrap_or(u32::MAX);
        self.providers.insert(
            descriptor.id.clone(),
            ProviderEntry {
                descriptor,
                transport_url: transport_url.to_string(),
                enabled: true,
                position,
                scopes: None,
            },
        );
    }

    /// Enabled providers, best priority first.
    pub fn providers_by_priority(&self) -> Vec<&ProviderEntry> {
        let mut list: Vec<&ProviderEntry> = self.providers.values().collect();
        list.sort_by_key(|p| (p.position, p.descriptor.id.clone()));
        list
    }

    /// Priority of a provider (unknown ones last).
    pub fn position_of(&self, provider: &ProviderId) -> u32 {
        self.providers
            .get(provider)
            .map_or(u32::MAX, |p| p.position)
    }

    pub(crate) fn alloc_req(&mut self) -> RequestId {
        self.next_req = self.next_req.wrapping_add(1);
        RequestId(self.next_req)
    }

    pub(crate) fn touch(&mut self, id: QueryId) {
        self.touched.insert(id);
    }

    /// Records that providers were added, removed, enabled, disabled, reordered, rescoped
    /// or got a new manifest. Also marks the addons views as changed.
    pub(crate) fn providers_changed(&mut self) {
        self.providers_changed = true;
        self.touch_addons();
    }

    /// Marks every addons query as changed (providers or health changed).
    pub(crate) fn touch_addons(&mut self) {
        let ids: Vec<QueryId> = self
            .queries
            .iter()
            .filter(|(_, q)| matches!(q.data, QueryData::Addons))
            .map(|(id, _)| *id)
            .collect();
        self.touched.extend(ids);
    }
}
