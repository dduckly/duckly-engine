//! Subtitle candidates and language tags.

use serde::{Deserialize, Serialize};
use url::Url;

use crate::ProviderId;

/// A language tag. Normalized to ISO 639-1 when we can map it (later),
/// otherwise the raw text, trimmed and lowercased.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct LangTag(pub String);

impl LangTag {
    /// Creates a tag from raw text (trimmed and lowercased; no code mapping yet).
    pub fn new(raw: impl AsRef<str>) -> Self {
        Self(raw.as_ref().trim().to_lowercase())
    }

    /// Borrows the underlying string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Where a subtitle came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SubOrigin {
    /// Returned by a subtitles provider.
    Provider,
    /// Listed inside a stream object.
    EmbeddedInStream,
    /// A file next to the video, reported by the host app.
    Sidecar,
    /// A track inside the video container, reported by the player.
    Container,
}

/// One subtitle we could show.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubtitleCandidate {
    /// Where to download it.
    pub url: Url,
    /// Language of the subtitle.
    pub lang: LangTag,
    /// How we got it.
    pub origin: SubOrigin,
    /// Which provider returned it, if any.
    pub provider: Option<ProviderId>,
}

/// Facts about the video file that help a provider find matching subtitles.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SubtitleHints {
    /// Hash of the video file.
    pub video_hash: Option<String>,
    /// Size of the video file in bytes.
    pub video_size: Option<u64>,
    /// Original file name.
    pub filename: Option<String>,
}
