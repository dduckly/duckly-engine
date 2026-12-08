//! Snapshots that subscribers of a live query receive.

use std::time::Duration;

use duckly_model::{
    CatalogDescriptor, ContentType, FailureKind, LibraryItem, MediaDetails, MediaPreview, MediaRef,
    NotEligibleReason, Preferences, ProviderId, ResourceKind, StreamCandidate, SubtitleCandidate,
    Unsupported, Url, VideoRef,
};
use serde::{Deserialize, Serialize};

use crate::ApiError;

/// Why a provider was not asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SkipReason {
    /// It does not serve this resource, type or id.
    NotEligible(NotEligibleReason),
    /// The user switched it off.
    Disabled,
    /// It failed too often lately; it is rested for a while.
    CircuitOpen,
    /// The user did not allow this provider to receive this kind of request.
    Policy,
}

/// What happened with one provider target. Empty, Failed and Skipped are different things.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum AddonOutcome {
    /// Asked, no answer yet.
    Pending,
    /// Answered with items.
    Ok {
        /// How many items.
        count: usize,
        /// How long it took.
        elapsed: Duration,
    },
    /// Answered, but with nothing.
    Empty {
        /// How long it took.
        elapsed: Duration,
    },
    /// Did not deliver.
    Failed {
        /// Why.
        kind: FailureKind,
        /// How long it took, when it answered at all.
        elapsed: Option<Duration>,
    },
    /// Never asked.
    Skipped(SkipReason),
}

impl AddonOutcome {
    /// True while waiting for an answer.
    pub fn is_pending(&self) -> bool {
        matches!(self, Self::Pending)
    }
}

/// The outcome of one target of a query.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetOutcome {
    /// The provider.
    pub provider: ProviderId,
    /// Which part of it, e.g. `movie/top`; `*` for the provider as a whole.
    pub target: String,
    /// What happened.
    pub outcome: AddonOutcome,
}

/// State of something loaded once.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Loadable<T> {
    /// Nothing asked yet.
    Idle,
    /// Waiting.
    Loading,
    /// Here it is.
    Ready(T),
    /// It could not be loaded.
    Failed(ApiError),
}

/// One search result, merged across providers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchHit {
    /// The item.
    pub media: MediaRef,
    /// Display title.
    pub title: String,
    /// Poster image.
    pub poster: Option<Url>,
    /// Free-text year.
    pub year_text: Option<String>,
    /// Provider whose entry is shown.
    pub provider: ProviderId,
    /// Id of that provider's catalog the entry came from (decision 044).
    pub catalog_id: String,
    /// Name of that catalog, e.g. `Popular`.
    pub catalog_name: String,
    /// Other providers that returned the same item.
    pub also_from: Vec<ProviderId>,
}

/// A search.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchView {
    /// What was searched.
    pub query: String,
    /// Merged and ranked results.
    pub hits: Vec<SearchHit>,
    /// One entry per provider target.
    pub outcomes: Vec<TargetOutcome>,
    /// No target is pending any more.
    pub complete: bool,
}

/// One catalog shown as a row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShelfView {
    /// Row title.
    pub title: String,
    /// Content type of the catalog (`movie`, `series`, …); titles alone repeat across types.
    pub content_type: ContentType,
    /// The provider.
    pub provider: ProviderId,
    /// Items loaded so far.
    pub state: Loadable<Vec<MediaPreview>>,
    /// Offset of the next page; `None` at the end of the list.
    pub next_skip: Option<u32>,
    /// A `LoadMore` is in flight.
    pub loading_more: bool,
}

/// The home screen: one shelf per feed catalog.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HomeView {
    /// Shelves in provider priority order.
    pub shelves: Vec<ShelfView>,
}

/// Details of one item.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MetaView {
    /// The details.
    pub state: Loadable<Box<MediaDetails>>,
    /// One entry per provider tried.
    pub outcomes: Vec<TargetOutcome>,
}

/// One line of "why is this stream ranked here".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScoreReason {
    /// Short label, e.g. `resolution 1080p`.
    pub label: String,
    /// Points added (or taken away).
    pub points: i32,
}

/// A stream with its score and the reasons for it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RankedStream {
    /// The stream, with attributes filled in.
    pub stream: StreamCandidate,
    /// Sum of all reasons.
    pub score: i32,
    /// Why it got that score. Never empty for a scored stream.
    pub reasons: Vec<ScoreReason>,
    /// Other providers that offered the same source.
    pub also_from: Vec<ProviderId>,
    /// Set when this build cannot play it.
    pub unsupported: Option<Unsupported>,
    /// Playing it downloads a file (a torrent), so the user may choose to keep it.
    #[serde(default)]
    pub can_keep: bool,
}

/// Ranked streams for one video.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StreamsView {
    /// Playable streams, best first.
    pub items: Vec<RankedStream>,
    /// Streams this build cannot play (hidden by default, kept for diagnostics).
    pub unsupported: Vec<RankedStream>,
    /// One entry per provider target.
    pub outcomes: Vec<TargetOutcome>,
    /// No target is pending any more.
    pub complete: bool,
}

/// Subtitles for one video.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubtitlesView {
    /// Best first, one per URL.
    pub items: Vec<SubtitleCandidate>,
    /// One entry per provider target.
    pub outcomes: Vec<TargetOutcome>,
    /// No target is pending any more.
    pub complete: bool,
}

/// How a provider is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HealthState {
    /// Works.
    Healthy,
    /// Works, but fails or is resting sometimes.
    Degraded,
    /// Resting after too many failures.
    Down,
}

/// Health numbers of a provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthView {
    /// Summary.
    pub state: HealthState,
    /// Successful calls in the recent window, in percent.
    pub success_percent: u8,
    /// Smoothed latency of successful calls.
    pub latency: Duration,
    /// Last failure, if any.
    pub last_failure: Option<FailureKind>,
}

/// One installed provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddonView {
    /// Id.
    pub id: ProviderId,
    /// Name.
    pub name: String,
    /// Version.
    pub version: String,
    /// Switched on.
    pub enabled: bool,
    /// Priority, 0 is first.
    pub position: u32,
    /// Runs on the user's machine or LAN.
    pub local: bool,
    /// Resources it may receive; `None` is all.
    pub scopes: Option<Vec<ResourceKind>>,
    /// May receive the video file hash.
    pub send_video_hash: bool,
    /// How it is doing.
    pub health: HealthView,
    /// Short description from the manifest (decision 044).
    pub description: Option<String>,
    /// Logo; load it with `fetch_image`, like posters.
    pub logo: Option<Url>,
    /// What it serves, in manifest order, without repeats.
    pub resources: Vec<ResourceKind>,
    /// Content types it handles, without repeats.
    pub types: Vec<ContentType>,
    /// Its catalogs. Those with role `Feed` or `Searchable` are rows on Home.
    pub catalogs: Vec<CatalogDescriptor>,
    /// Has a settings page.
    pub configurable: bool,
    /// Must be set up on its settings page before it works.
    pub configuration_required: bool,
    /// The settings page, `<base>/configure`, when it has one. Contains the addon's
    /// token like its manifest URL: open it in the browser, never log it.
    pub configure_url: Option<Url>,
}

/// Several enabled providers serve the same streams.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverlapWarning {
    /// Content type they share.
    pub content_type: String,
    /// Id prefix they share (`*` for any id).
    pub prefix: String,
    /// The providers.
    pub providers: Vec<ProviderId>,
}

/// Installed providers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddonsView {
    /// In priority order.
    pub providers: Vec<AddonView>,
    /// Suggestions to set priority or disable one.
    pub overlap: Vec<OverlapWarning>,
}

/// One started, unfinished item: the video watched most recently.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContinueItem {
    /// The item, to open its details.
    pub media: MediaRef,
    /// The video to play on.
    pub video: VideoRef,
    /// Title of the item (the media id when it was played without its details open).
    pub title: String,
    /// Title of the video inside the item, e.g. the episode name.
    pub video_title: Option<String>,
    /// Poster of the item.
    pub poster: Option<Url>,
    /// Where playback stopped.
    pub position_ms: u64,
    /// Length, when the player reported it.
    pub duration_ms: Option<u64>,
}

/// Continue watching: started and not finished, most recently watched first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContinueView {
    /// One entry per item.
    pub items: Vec<ContinueItem>,
}

/// The library: saved titles, most recently added first. Movies and series are told
/// apart by `media.content_type`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryView {
    /// The saved titles.
    pub items: Vec<LibraryItem>,
}

/// Any view.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum View {
    /// See `AddonsView`.
    Addons(AddonsView),
    /// See `HomeView`.
    Home(HomeView),
    /// See `ShelfView`.
    Shelf(ShelfView),
    /// See `SearchView`.
    Search(SearchView),
    /// See `MetaView`.
    Meta(MetaView),
    /// See `StreamsView`.
    Streams(StreamsView),
    /// See `SubtitlesView`.
    Subtitles(SubtitlesView),
    /// See `ContinueView`.
    Continue(ContinueView),
    /// The user's preferences.
    Preferences(Preferences),
    /// See `LibraryView`.
    Library(LibraryView),
}
