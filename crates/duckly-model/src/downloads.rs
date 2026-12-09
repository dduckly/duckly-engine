//! Files the engine downloaded to play them (torrents): what the user sees in a
//! downloads list.

use serde::{Deserialize, Serialize};

use crate::VideoRef;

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
    /// What is happening right now (for `explain` and a status line).
    #[serde(default)]
    pub activity: DownloadActivity,
    /// The video it was last played as; `None` for downloads from before decision 049.
    #[serde(default)]
    pub video: Option<VideoRef>,
}

/// Live state of a download: peers, speeds and where the player reads.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadActivity {
    /// Getting ready: checking the files on disk.
    pub starting: bool,
    /// Why it stopped, when it failed.
    pub error: Option<String>,
    /// Peers connected now.
    pub peers: u32,
    /// Peers known from the DHT, trackers and other peers.
    pub peers_known: u32,
    /// Download speed, bytes per second.
    pub down_rate: u64,
    /// Upload speed, bytes per second.
    pub up_rate: u64,
    /// Where in the file the player read last (only while watching).
    pub read_at: Option<u64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_item_without_activity_still_parses() {
        let json = r#"{"id":"abc","title":null,"name":null,"size":10,"downloaded":5,
            "uploaded":0,"complete":false,"kept":true,"seeding":false,"paused":false,
            "watching":false}"#;
        let item: DownloadInfo = serde_json::from_str(json).expect("parses");
        assert_eq!(item.activity, DownloadActivity::default());
    }
}
