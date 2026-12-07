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

/// What the resolver needs from a BitTorrent client.
#[async_trait]
pub trait TorrentBackend: Send + Sync {
    /// Adds the torrent (or finds it when it is already added) and waits until its
    /// metadata is known. Must be cancel-safe: the resolver drops it on timeout.
    async fn open(&self, spec: &TorrentSpec) -> Result<Opened, BackendError>;

    /// Selects one file for download and returns it as random-access bytes. Reads wait
    /// for missing pieces; pieces near the read position are fetched first. With `keep`
    /// the file is never removed by the cache policy.
    async fn stream(
        &self,
        info_hash: &str,
        file: &TorrentFile,
        keep: bool,
    ) -> Result<Arc<dyn ByteSource>, BackendError>;
}
