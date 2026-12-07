//! The persistence port. Writes are described as `StoreOp` values by the core.

use async_trait::async_trait;
use duckly_model::{ProviderDescriptor, ProviderId, ResourceKind, StreamId, VideoRef};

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
    /// Save progress.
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
