//! Titles the user saved to watch later (decision 047).

use serde::{Deserialize, Serialize};

use crate::{MediaRef, Timestamp, Url};

/// One saved title.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryItem {
    /// The title; its `content_type` tells movies from series.
    pub media: MediaRef,
    /// Name to show (the media id when the engine knew no name).
    pub title: String,
    /// Poster; load it with `fetch_image`.
    pub poster: Option<Url>,
    /// When it was added. The engine sets it when saving; the core leaves it `None`.
    pub added_at: Option<Timestamp>,
}
