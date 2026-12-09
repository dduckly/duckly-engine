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
    /// Trailers, best first (decision 051).
    #[serde(default)]
    pub trailers: Vec<Trailer>,
}

/// A trailer on YouTube. Only the video id comes from the addon; the URL is built here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trailer {
    /// Label from the addon, e.g. `"Official Trailer"`.
    pub title: Option<String>,
    /// The YouTube video id (11 characters of `A-Z a-z 0-9 _ -`).
    pub youtube_id: String,
    /// `https://www.youtube.com/watch?v=<id>`: open it in the browser or a player.
    pub url: Url,
}

impl Trailer {
    /// A trailer for a valid YouTube id; `None` for anything else.
    pub fn youtube(id: &str, title: Option<String>) -> Option<Self> {
        let id = id.trim();
        let valid = id.len() == 11
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
        if !valid {
            return None;
        }
        let url = Url::parse(&format!("https://www.youtube.com/watch?v={id}")).ok()?;
        Some(Self {
            title,
            youtube_id: id.to_string(),
            url,
        })
    }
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
            trailers: Vec::new(),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_real_youtube_ids_make_a_trailer() {
        let t = Trailer::youtube(" aBc_-123XyZ ", Some("Trailer".to_string())).expect("valid");
        assert_eq!(
            t.url.as_str(),
            "https://www.youtube.com/watch?v=aBc_-123XyZ"
        );
        assert_eq!(t.youtube_id, "aBc_-123XyZ");
        for bad in [
            "",
            "short",
            "aBc_-123XyZ0",
            "abc&v=12345",
            "../../12345",
            "aBc 123XyZ!",
        ] {
            assert!(Trailer::youtube(bad, None).is_none(), "{bad}");
        }
    }

    #[test]
    fn details_saved_without_trailers_still_load() {
        let d = MediaDetails::new(
            MediaRef::new(crate::ContentType::movie(), "tt1"),
            "Film",
            ProviderId::new("a"),
        );
        let mut json = serde_json::to_value(&d).expect("json");
        if let Some(map) = json.as_object_mut() {
            map.remove("trailers");
        }
        let back: MediaDetails = serde_json::from_value(json).expect("parses");
        assert!(back.trailers.is_empty());
    }
}
