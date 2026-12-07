//! Files the engine downloaded to play them (torrents): what the user sees in a
//! downloads list.

use serde::{Deserialize, Serialize};

/// One downloaded (or downloading) item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadInfo {
    /// Stable id (the torrent's info hash).
    pub id: String,
    /// What the user played, e.g. "The Matrix". Known for items played in this engine.
    pub title: Option<String>,
    /// Name inside the download (torrent name).
    pub name: Option<String>,
    /// Bytes of the selected files.
    pub size: u64,
    /// Bytes of them on disk.
    pub downloaded: u64,
    /// Bytes sent to other peers.
    pub uploaded: u64,
    /// Every selected byte is on disk.
    pub complete: bool,
    /// The user keeps it after watching (it is not part of the cache).
    pub kept: bool,
    /// Shared with other peers right now (kept, complete and not paused).
    pub seeding: bool,
    /// Not downloading or uploading.
    pub paused: bool,
    /// A player is reading it right now.
    pub watching: bool,
}
