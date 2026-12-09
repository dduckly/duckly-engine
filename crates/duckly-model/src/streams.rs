//! Where a stream comes from, and hints about how to play it.

use serde::{Deserialize, Serialize};
use url::Url;

use crate::{LangTag, ProviderId, StreamId, SubtitleCandidate};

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

/// Video resolution, ordered from lowest to highest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Resolution {
    /// 480p.
    P480,
    /// 720p.
    P720,
    /// 1080p.
    P1080,
    /// 2160p (4K, UHD).
    P2160,
}

/// Video codec.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Codec {
    /// H.264 / AVC / x264.
    H264,
    /// H.265 / HEVC / x265.
    Hevc,
    /// AV1.
    Av1,
}

/// High dynamic range format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Hdr {
    /// HDR10.
    Hdr10,
    /// HDR10+.
    Hdr10Plus,
    /// Dolby Vision.
    DolbyVision,
}

/// Kind of release the video was made from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SourceKind {
    /// Web download.
    WebDl,
    /// Web rip.
    WebRip,
    /// Blu-ray.
    BluRay,
    /// Blu-ray rip.
    BdRip,
    /// Television capture.
    Hdtv,
    /// Camera recording.
    Cam,
}

/// Audio format (decision 050).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum AudioFormat {
    /// Dolby TrueHD.
    TrueHd,
    /// DTS:X.
    DtsX,
    /// DTS-HD Master Audio.
    DtsHdMa,
    /// DTS.
    Dts,
    /// Dolby Digital Plus (E-AC-3, DD+, DDP).
    Eac3,
    /// Dolby Digital (AC-3, DD).
    Ac3,
    /// FLAC.
    Flac,
    /// AAC.
    Aac,
    /// Opus.
    Opus,
    /// MP3.
    Mp3,
}

/// Audio channel layout (decision 050).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum AudioChannels {
    /// 1.0.
    Mono,
    /// 2.0.
    Stereo,
    /// 5.1.
    Surround51,
    /// 7.1.
    Surround71,
}

/// Facts guessed from a stream's name and title. Heuristic: may be wrong or missing.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StreamAttrs {
    /// Resolution, if found.
    pub resolution: Option<Resolution>,
    /// Codec, if found.
    pub codec: Option<Codec>,
    /// HDR format, if found.
    pub hdr: Option<Hdr>,
    /// Release kind, if found.
    pub source_kind: Option<SourceKind>,
    /// Size in bytes, if found.
    pub size_bytes: Option<u64>,
    /// Audio languages, if found.
    pub audio_langs: Vec<LangTag>,
    /// Peers sharing the whole file (torrents), if the provider said so.
    #[serde(default)]
    pub seeders: Option<u32>,
    /// Audio format, the best one named.
    #[serde(default)]
    pub audio: Option<AudioFormat>,
    /// Dolby Atmos (on top of TrueHD or DD+).
    #[serde(default)]
    pub atmos: bool,
    /// Audio channels, the most named.
    #[serde(default)]
    pub channels: Option<AudioChannels>,
    /// Fraction of attributes found, from 0.0 to 1.0.
    pub confidence: f32,
}

/// One playable option for a video, as offered by one provider.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StreamCandidate {
    /// Stable id of this stream.
    pub id: StreamId,
    /// Which provider offered it.
    pub provider: ProviderId,
    /// Where it comes from.
    pub source: StreamSource,
    /// Original `name` from the provider. Never discarded.
    pub raw_name: Option<String>,
    /// Original `description` or `title` from the provider. Never discarded.
    pub raw_title: Option<String>,
    /// Attributes guessed from the raw texts.
    pub attrs: StreamAttrs,
    /// Extra hints from the provider.
    pub hints: StreamHints,
    /// Subtitles that came inside the stream object.
    pub embedded_subtitles: Vec<SubtitleCandidate>,
}
