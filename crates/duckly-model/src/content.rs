//! Content typing and references to media items.

use std::fmt;

use serde::{Deserialize, Serialize};

/// Open set of content types. Well-known values are exposed as constants,
/// but addons may define their own (e.g. `"anime"`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ContentType(pub String);

impl ContentType {
    /// Well-known type: movie.
    pub const MOVIE: &'static str = "movie";
    /// Well-known type: series.
    pub const SERIES: &'static str = "series";
    /// Well-known type: channel.
    pub const CHANNEL: &'static str = "channel";
    /// Well-known type: tv.
    pub const TV: &'static str = "tv";
    /// Well-known type: other.
    pub const OTHER: &'static str = "other";

    /// Creates a content type from anything string-like.
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// Shortcut for the `movie` type.
    pub fn movie() -> Self {
        Self::new(Self::MOVIE)
    }

    /// Shortcut for the `series` type.
    pub fn series() -> Self {
        Self::new(Self::SERIES)
    }

    /// Borrows the underlying string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ContentType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// An item in a catalog: a movie, a series or a channel.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct MediaRef {
    /// Type of the item.
    pub content_type: ContentType,
    /// Provider-defined id, e.g. `tt0000001`.
    pub id: String,
}

impl MediaRef {
    /// Creates a reference to a media item.
    pub fn new(content_type: ContentType, id: impl Into<String>) -> Self {
        Self {
            content_type,
            id: id.into(),
        }
    }
}

/// A playable unit. For movies the id equals the media id;
/// for episodes it looks like `tt0108778:1:1` (show:season:episode).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct VideoRef {
    /// Type of the item this video belongs to.
    pub content_type: ContentType,
    /// Provider-defined video id.
    pub id: String,
}

impl VideoRef {
    /// Creates a reference to a playable video.
    pub fn new(content_type: ContentType, id: impl Into<String>) -> Self {
        Self {
            content_type,
            id: id.into(),
        }
    }
}
