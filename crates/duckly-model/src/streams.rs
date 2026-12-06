//! Where a stream comes from, and hints about how to play it.

use serde::{Deserialize, Serialize};
use url::Url;

/// The origin of a stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum StreamSource {
    /// A direct http, https or rtmp link.
    Url {
        /// The link.
        url: Url,
    },
    /// A YouTube video.
    #[serde(rename = "youtube")]
    YouTube {
        /// The YouTube video id.
        video_id: String,
    },
    /// A link to open outside the app.
    External {
        /// The link.
        url: Url,
    },
    /// A torrent. Parsed and kept, but not playable in this build.
    Torrent {
        /// Hex info hash.
        info_hash: String,
        /// Which file inside the torrent; `None` means the largest.
        file_idx: Option<u32>,
        /// Extra tracker or peer strings.
        sources: Vec<String>,
    },
    /// A shape we do not understand. Kept as-is, never dropped.
    Unknown(serde_json::Value),
}

impl StreamSource {
    /// A short stable name of the variant, handy for logs and diagnostics.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Url { .. } => "url",
            Self::YouTube { .. } => "youtube",
            Self::External { .. } => "external",
            Self::Torrent { .. } => "torrent",
            Self::Unknown(_) => "unknown",
        }
    }
}

/// Extra facts about a stream that help playback and subtitle lookup.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamHints {
    /// Streams with the same group should be chosen again for the next episode.
    pub binge_group: Option<String>,
    /// The provider says a browser player cannot play it. Native clients ignore it.
    pub not_web_ready: bool,
    /// Request headers the provider wants us to send.
    pub proxy_request_headers: Vec<(String, String)>,
    /// Hash of the video file, used for subtitle matching.
    pub video_hash: Option<String>,
    /// Size of the video file in bytes.
    pub video_size: Option<u64>,
    /// Original file name.
    pub filename: Option<String>,
    /// Allowed countries, ISO 3166-1 alpha-3, lowercase.
    pub country_whitelist: Vec<String>,
}
