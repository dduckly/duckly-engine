//! The persistence port. Writes are described as `StoreOp` values by the core.

use async_trait::async_trait;
use duckly_model::{
    LibraryItem, MediaRef, Preferences, ProviderDescriptor, ProviderId, ResourceKind, StreamId,
    Timestamp, Url, VideoRef,
};

/// An installed provider as it is saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredProvider {
    /// What it can do.
    pub descriptor: ProviderDescriptor,
    /// Manifest URL. A secret: may contain a token.
    pub transport_url: String,
    /// Switched on.
    pub enabled: bool,
    /// Priority, 0 is first.
    pub position: u32,
    /// Resources it may receive; `None` is all.
    pub scopes: Option<Vec<ResourceKind>>,
}

/// How far a video was watched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Progress {
    /// The video.
    pub video: VideoRef,
    /// Last known position.
    pub position_ms: u64,
    /// Length, when known.
    pub duration_ms: Option<u64>,
    /// Watched to the end (or past the threshold).
    pub watched: bool,
    /// The item the video belongs to, when known (decision 043).
    pub media: Option<MediaRef>,
    /// Title of the item, e.g. the series name.
    pub title: Option<String>,
    /// Title of the video inside the item, e.g. the episode name.
    pub video_title: Option<String>,
    /// Poster of the item.
    pub poster: Option<Url>,
    /// When it was last saved. The engine sets it on writing; the core leaves it `None`.
    pub updated_at: Option<Timestamp>,
}

impl Progress {
    /// Nothing watched yet, nothing known about the item.
    pub fn new(video: VideoRef) -> Self {
        Self {
            video,
            position_ms: 0,
            duration_ms: None,
            watched: false,
            media: None,
            title: None,
            video_title: None,
            poster: None,
            updated_at: None,
        }
    }
}

/// A stream that actually played, for continuity and the memory scorer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamMemory {
    /// The video it played.
    pub video: VideoRef,
    /// Which stream.
    pub stream: StreamId,
    /// Who offered it.
    pub provider: ProviderId,
    /// Its binge group, used to pick the same kind of stream for the next episode.
    pub binge_group: Option<String>,
}

/// One write. The store applies them in order, from a single writer.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum StoreOp {
    /// Insert or replace a provider.
    UpsertProvider(StoredProvider),
    /// Delete a provider.
    RemoveProvider(ProviderId),
    /// Switch a provider on or off.
    SetProviderEnabled(ProviderId, bool),
    /// New priority order.
    SetProviderOrder(Vec<ProviderId>),
    /// Save progress. `None` fields keep what is saved already.
    UpsertProgress(Progress),
    /// Mark watched or not.
    SetWatched {
        /// The video.
        video: VideoRef,
        /// New state.
        watched: bool,
    },
    /// Remember a stream that played.
    RememberStream(StreamMemory),
    /// Replace the user's preferences (decision 045).
    SetPreferences(Preferences),
    /// Save a title to the library (decision 047). Adding it again keeps one entry.
    LibraryAdd(LibraryItem),
    /// Take a title out of the library.
    LibraryRemove(MediaRef),
}

/// Everything loaded at startup.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StoreSnapshot {
    /// Installed providers.
    pub providers: Vec<StoredProvider>,
    /// Watch progress.
    pub progress: Vec<Progress>,
    /// Streams that played.
    pub memory: Vec<StreamMemory>,
    /// Saved preferences; `None` until the user saves any (or when they no longer parse).
    pub preferences: Option<Preferences>,
    /// The library, most recently added first.
    pub library: Vec<LibraryItem>,
}

/// The store could not do its job.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("store error: {0}")]
pub struct StoreError(pub String);

/// Saves and loads user data.
#[async_trait]
pub trait Store: Send + Sync {
    /// Loads everything at startup.
    async fn load_snapshot(&self) -> Result<StoreSnapshot, StoreError>;
    /// Applies one write. Called from a single writer, in order.
    async fn apply(&self, op: StoreOp) -> Result<(), StoreError>;
}
