//! One-off notifications from the engine.

use std::time::Duration;

use duckly_model::{ProviderId, RequestId, SubtitleCandidate, Unsupported, Url};
use serde::{Deserialize, Serialize};

/// Machine-readable class of an `ApiError`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ErrorCode {
    /// The thing asked for does not exist (any more).
    NotFound,
    /// The input could not be used.
    InvalidInput,
    /// Not possible in this build.
    Unsupported,
    /// A provider did not deliver.
    ProviderFailed,
    /// A preview or session ran out of time.
    Expired,
}

/// An error a client can show and act on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiError {
    /// Machine-readable class.
    pub code: ErrorCode,
    /// Human-readable text, already redacted.
    pub message: String,
    /// Whether trying again may help.
    pub retryable: bool,
    /// Set when the reason is a missing capability of this build.
    pub unsupported: Option<Unsupported>,
}

impl ApiError {
    /// Creates an error that is not worth retrying.
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            retryable: false,
            unsupported: None,
        }
    }

    /// An error caused by a missing capability of this build.
    pub fn unsupported(reason: Unsupported) -> Self {
        Self {
            code: ErrorCode::Unsupported,
            message: format!("not supported in this build: {reason:?}"),
            retryable: false,
            unsupported: Some(reason),
        }
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ApiError {}

/// Where the player should get the video.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PlayTarget {
    /// The player opens the URL itself, sending these headers.
    Direct {
        /// The video URL.
        url: Url,
        /// Request headers, already restricted to an allowlist.
        headers: Vec<(String, String)>,
    },
    /// Reserved: a local gateway serves the bytes. Never produced without a gateway.
    Gateway {
        /// Loopback URL of the gateway session.
        url: Url,
        /// Session id.
        session: String,
    },
}

/// Everything the player needs to start.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayHandle {
    /// Where to read the video.
    pub target: PlayTarget,
    /// Subtitles known so far; more may arrive through a `Subtitles` query.
    pub subtitles: Vec<SubtitleCandidate>,
    /// Resume position, if the video was watched before.
    pub start_at: Option<Duration>,
    /// Title to show.
    pub title: String,
}

/// What a provider looks like before it is installed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallPreview {
    /// Pass back in `ConfirmInstall`.
    pub preview_id: u64,
    /// Provider id it will get.
    pub provider: ProviderId,
    /// Addon name.
    pub name: String,
    /// Addon version.
    pub version: String,
    /// Host of the manifest URL, shown so the user can spot look-alike domains.
    pub domain: String,
    /// Resources it serves, e.g. `stream`.
    pub resources: Vec<String>,
    /// Content types it serves.
    pub types: Vec<String>,
    /// Problems that block the install.
    pub errors: Vec<String>,
    /// Things the user should know before confirming.
    pub warnings: Vec<String>,
}

/// Importance of a notice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    /// For information.
    Info,
    /// Something went partly wrong.
    Warning,
    /// Something failed.
    Error,
}

/// A one-off notification.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Event {
    /// Answer to `InstallAddon`.
    InstallPreview(InstallPreview),
    /// A provider was installed.
    AddonInstalled(ProviderId),
    /// Something about a provider the user should know.
    AddonWarning(ProviderId, String),
    /// Answer to `PreparePlayback`: ready to play.
    PlaybackReady {
        /// Request id of the preparation.
        request: RequestId,
        /// What the player needs.
        handle: PlayHandle,
    },
    /// Answer to `PreparePlayback`: it cannot be played.
    PlaybackFailed {
        /// Request id of the preparation.
        request: RequestId,
        /// Why.
        error: ApiError,
    },
    /// Open this link outside the app (browser or another app).
    OpenExternal(Url),
    /// General notice.
    Notice {
        /// Importance.
        level: Level,
        /// Text to show.
        message: String,
    },
}
