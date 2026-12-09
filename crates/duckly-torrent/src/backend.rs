//! The seam between the resolver and the BitTorrent library. The librqbit adapter
//! implements it; tests use a fake, so the resolver logic is tested without a swarm.

use std::sync::Arc;

use async_trait::async_trait;
use duckly_ports::ByteSource;

use crate::select::TorrentFile;
use crate::spec::TorrentSpec;

/// A torrent whose metadata is known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opened {
    /// Torrent name from the metadata.
    pub name: Option<String>,
    /// Its files.
    pub files: Vec<TorrentFile>,
}

/// The BitTorrent library failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendError(pub String);

/// How a file is streamed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StreamOptions {
    /// Keep the file after watching: never removed by the cache, completed in the
    /// background, then seeded.
    pub keep: bool,
    /// What the user plays, for the downloads list.
    pub title: Option<String>,
    /// The video being played, to play the download again as it (decision 049).
    pub video: Option<duckly_model::VideoRef>,
}

/// What the resolver needs from a BitTorrent client.
#[async_trait]
pub trait TorrentBackend: Send + Sync {
    /// Adds the torrent (or finds it when it is already added) and waits until its
    /// metadata is known. Must be cancel-safe: the resolver drops it on timeout.
    async fn open(&self, spec: &TorrentSpec) -> Result<Opened, BackendError>;

    /// Selects one file for download and returns it as random-access bytes. Reads wait
    /// for missing pieces; pieces near the read position are fetched first.
    async fn stream(
        &self,
        info_hash: &str,
        file: &TorrentFile,
        opts: &StreamOptions,
    ) -> Result<Arc<dyn ByteSource>, BackendError>;
}
