//! Detailed information about one media item.

use serde::{Deserialize, Serialize};
use url::Url;

use crate::{MediaRef, ProviderId, Timestamp, VideoRef};

/// One playable entry of a series or channel (an episode).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoEntry {
    /// Video id used for stream and subtitle requests, e.g. `tt0000002:1:1`.
    pub id: String,
    /// Display title.
    pub title: String,
    /// Season number, if known.
    pub season: Option<u32>,
    /// Episode number, if known.
    pub episode: Option<u32>,
    /// Release date, if known.
    pub released: Option<Timestamp>,
    /// Thumbnail image.
    pub thumbnail: Option<Url>,
    /// Short description.
    pub overview: Option<String>,
}

impl VideoEntry {
    /// Creates an entry with only the required fields.
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            season: None,
            episode: None,
            released: None,
            thumbnail: None,
            overview: None,
        }
    }
}

/// Full details of a movie, series or channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaDetails {
    /// The item these details describe.
    pub media: MediaRef,
    /// Display title.
    pub title: String,
    /// Long description.
    pub description: Option<String>,
    /// Poster image.
    pub poster: Option<Url>,
    /// Background image.
    pub background: Option<Url>,
    /// Logo image.
    pub logo: Option<Url>,
    /// Genres.
    pub genres: Vec<String>,
    /// Free text such as `"136 min"`; never parsed.
    pub runtime_text: Option<String>,
    /// Release date.
    pub released: Option<Timestamp>,
    /// Free text such as `"8.7"`; never parsed.
    pub rating_text: Option<String>,
    /// Cast members.
    pub cast: Vec<String>,
    /// Directors.
    pub directors: Vec<String>,
    /// Episodes for series and channels; empty for movies.
    pub videos: Vec<VideoEntry>,
    /// Video to play by default, if the provider says so.
    pub default_video_id: Option<String>,
    /// Which provider returned it.
    pub provider: ProviderId,
}

impl MediaDetails {
    /// Creates details with only the required fields; everything else is empty.
    pub fn new(media: MediaRef, title: impl Into<String>, provider: ProviderId) -> Self {
        Self {
            media,
            title: title.into(),
            description: None,
            poster: None,
            background: None,
            logo: None,
            genres: Vec::new(),
            runtime_text: None,
            released: None,
            rating_text: None,
            cast: Vec::new(),
            directors: Vec::new(),
            videos: Vec::new(),
            default_video_id: None,
            provider,
        }
    }

    /// The video to play for an item without episodes (a movie).
    /// Uses `default_video_id` when present, otherwise the media id.
    pub fn movie_video(&self) -> VideoRef {
        let id = self
            .default_video_id
            .clone()
            .unwrap_or_else(|| self.media.id.clone());
        VideoRef::new(self.media.content_type.clone(), id)
    }
}
