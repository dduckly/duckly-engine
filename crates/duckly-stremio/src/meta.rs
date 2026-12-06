//! Meta response: wire types and tolerant parsing.

use duckly_model::{
    ContentType, MediaDetails, MediaRef, Parsed, ProviderId, Timestamp, VideoEntry, Warning,
};
use serde::Deserialize;
use serde_json::Value;

use crate::dates::parse_iso8601;
use crate::manifest::lenient;
use crate::responses::{ResponseError, image_url};

#[derive(Deserialize)]
struct RawMetaResponse {
    meta: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawMeta {
    id: String,
    #[serde(rename = "type")]
    content_type: Option<String>,
    name: String,
    description: Option<String>,
    poster: Option<String>,
    background: Option<String>,
    logo: Option<String>,
    runtime: Option<String>,
    released: Option<String>,
    imdb_rating: Option<Value>,
    genres: Option<Value>,
    director: Option<Value>,
    cast: Option<Value>,
    videos: Option<Value>,
    behavior_hints: Option<Value>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RawHints {
    default_video_id: Option<String>,
}

#[derive(Deserialize)]
struct RawVideo {
    id: String,
    title: Option<String>,
    released: Option<String>,
    season: Option<Value>,
    episode: Option<Value>,
    thumbnail: Option<String>,
    overview: Option<String>,
}

/// Accepts a number or a numeric string; anything else is a warning.
fn number(raw: Option<Value>, path: &str, warnings: &mut Vec<Warning>) -> Option<u32> {
    let value = raw?;
    let parsed = match &value {
        Value::Number(n) => n.as_u64().and_then(|n| u32::try_from(n).ok()),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    };
    if parsed.is_none() {
        warnings.push(Warning::new(path, format!("not a number: {value}")));
    }
    parsed
}

/// Parses an ISO 8601 date; the caller knows the path, so the warning is made here.
fn date(raw: Option<String>, path: &str, warnings: &mut Vec<Warning>) -> Option<Timestamp> {
    let text = raw?;
    let parsed = parse_iso8601(&text);
    if parsed.is_none() {
        warnings.push(Warning::new(
            path,
            format!("not an ISO 8601 date: `{text}`"),
        ));
    }
    parsed
}

/// Some addons send the rating as text, some as a number.
fn rating_text(raw: Option<Value>) -> Option<String> {
    match raw? {
        Value::String(s) => Some(s),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn parse_videos(raw: Vec<Value>, warnings: &mut Vec<Warning>) -> Vec<VideoEntry> {
    let mut videos = Vec::new();
    for (i, value) in raw.into_iter().enumerate() {
        let path = format!("meta.videos[{i}]");
        let item: RawVideo = match serde_json::from_value(value) {
            Ok(item) => item,
            Err(e) => {
                warnings.push(Warning::new(path, e.to_string()));
                continue;
            }
        };

        let title = item.title.unwrap_or_else(|| item.id.clone());
        let mut entry = VideoEntry::new(item.id, title);
        entry.season = number(item.season, &format!("{path}.season"), warnings);
        entry.episode = number(item.episode, &format!("{path}.episode"), warnings);
        entry.released = date(item.released, &format!("{path}.released"), warnings);
        entry.thumbnail = image_url(item.thumbnail, &format!("{path}.thumbnail"), warnings);
        entry.overview = item.overview;
        videos.push(entry);
    }
    videos
}

/// Parses a meta response. `fallback_type` is used when the item has no `type`.
pub fn parse_meta(
    body: &[u8],
    provider: &ProviderId,
    fallback_type: &ContentType,
) -> Result<Parsed<MediaDetails>, ResponseError> {
    let response: RawMetaResponse = serde_json::from_slice(body)?;
    let raw: RawMeta = serde_json::from_value(response.meta)?;
    let mut warnings = Vec::new();

    let content_type = raw
        .content_type
        .as_deref()
        .map(ContentType::new)
        .unwrap_or_else(|| fallback_type.clone());
    let hints: RawHints = lenient(raw.behavior_hints, "meta.behaviorHints", &mut warnings);
    let raw_videos: Vec<Value> = lenient(raw.videos, "meta.videos", &mut warnings);

    let media = MediaRef::new(content_type, raw.id);
    let mut details = MediaDetails::new(media, raw.name, provider.clone());
    details.description = raw.description;
    details.poster = image_url(raw.poster, "meta.poster", &mut warnings);
    details.background = image_url(raw.background, "meta.background", &mut warnings);
    details.logo = image_url(raw.logo, "meta.logo", &mut warnings);
    details.genres = lenient(raw.genres, "meta.genres", &mut warnings);
    details.runtime_text = raw.runtime;
    details.released = date(raw.released, "meta.released", &mut warnings);
    details.rating_text = rating_text(raw.imdb_rating);
    details.cast = lenient(raw.cast, "meta.cast", &mut warnings);
    details.directors = lenient(raw.director, "meta.director", &mut warnings);
    details.default_video_id = hints.default_video_id;
    details.videos = parse_videos(raw_videos, &mut warnings);

    Ok(Parsed::with_warnings(details, warnings))
}
