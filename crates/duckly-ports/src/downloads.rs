//! Managing downloaded files (torrents): list, keep, seed, remove. Implemented by the
//! torrent backend; `NoDownloads` when the build has none (decision 040).

use async_trait::async_trait;
use duckly_model::DownloadInfo;

/// A downloads request could not be done.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DownloadError {
    /// No download with that id.
    #[error("no such download")]
    NotFound,
    /// Only kept downloads can be seeded or paused by the user.
    #[error("only kept downloads can seed")]
    NotKept,
    /// The download backend failed.
    #[error("{0}")]
    Failed(String),
}

/// What front ends can do with downloads.
#[async_trait]
pub trait Downloads: Send + Sync {
    /// Every download the engine knows, kept and cached.
    async fn list(&self) -> Vec<DownloadInfo>;

    /// Keep (`true`: never removed by the cache, completed in the background, then
    /// seeded) or return it to the cache (`false`).
    async fn set_keep(&self, id: &str, keep: bool) -> Result<(), DownloadError>;

    /// Share a kept download with other peers, or stop sharing it.
    async fn set_seeding(&self, id: &str, on: bool) -> Result<(), DownloadError>;

    /// Delete a download and its files now.
    async fn remove(&self, id: &str) -> Result<(), DownloadError>;

    /// The folder the files are in, to show it or open it (decision 046). `None` when
    /// there is nothing on disk.
    fn folder(&self) -> Option<std::path::PathBuf> {
        None
    }
}

/// Null Object: a build without downloads.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoDownloads;

#[async_trait]
impl Downloads for NoDownloads {
    async fn list(&self) -> Vec<DownloadInfo> {
        Vec::new()
    }

    async fn set_keep(&self, _id: &str, _keep: bool) -> Result<(), DownloadError> {
        Err(DownloadError::NotFound)
    }

    async fn set_seeding(&self, _id: &str, _on: bool) -> Result<(), DownloadError> {
        Err(DownloadError::NotFound)
    }

    async fn remove(&self, _id: &str) -> Result<(), DownloadError> {
        Err(DownloadError::NotFound)
    }
}
