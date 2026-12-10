//! Meta response: wire types and tolerant parsing.

use duckly_model::{
    ContentType, MediaDetails, MediaRef, Parsed, ProviderId, Timestamp, Trailer, VideoEntry,
    Warning,
};
use serde::Deserialize;
use serde_json::Value;

use crate::dates::parse_iso8601;
use crate::manifest::lenient;
use crate::responses::{ResponseError, image_url, text};

#[derive(Deserialize)]
struct RawMetaResponse {
    meta: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawMeta {
    id: Option<Value>,
    #[serde(rename = "type")]
    content_type: Option<Value>,
    name: Option<Value>,
    description: Option<Value>,
    poster: Option<Value>,
    background: Option<Value>,
    logo: Option<Value>,
    runtime: Option<Value>,
    released: Option<Value>,
    imdb_rating: Option<Value>,
    genres: Option<Value>,
    director: Option<Value>,
    cast: Option<Value>,
    videos: Option<Value>,
    behavior_hints: Option<Value>,
    trailers: Option<Value>,
    trailer_streams: Option<Value>,
}

/// Most trailers kept per item.
const MAX_TRAILERS: usize = 10;

/// Trailers from `trailerStreams` (`{title, ytId}`, newer) and `trailers`
/// (`{source, type}`, older; only type `Trailer` or none). Only YouTube ids are kept;
/// repeats are dropped.
fn parse_trailers(
    streams: Option<Value>,
    old: Option<Value>,
    warnings: &mut Vec<Warning>,
) -> Vec<Trailer> {
    let mut out: Vec<Trailer> = Vec::new();
    let mut add = |id: Option<String>, title: Option<String>, path: String| {
        let Some(id) = id else { return };
        match Trailer::youtube(&id, title) {
            Some(t) if !out.iter().any(|o| o.youtube_id == t.youtube_id) => {
                if out.len() < MAX_TRAILERS {
                    out.push(t);
                }
            }
            Some(_) => {}
            None => warnings.push(Warning::new(path, "not a YouTube video id")),
        }
    };
    let list = |raw: Option<Value>| match raw {
        Some(Value::Array(items)) => items,
        _ => Vec::new(),
    };
    for (i, item) in list(streams).into_iter().enumerate() {
        let id = item.get("ytId").and_then(Value::as_str).map(str::to_string);
        let title = item
            .get("title")
            .and_then(Value::as_str)
            .map(str::to_string);
        add(id, title, format!("meta.trailerStreams[{i}].ytId"));
    }
    for (i, item) in list(old).into_iter().enumerate() {
        let kind = item.get("type").and_then(Value::as_str);
        if kind.is_some_and(|k| !k.eq_ignore_ascii_case("trailer")) {
            continue;
        }
        let id = item
            .get("source")
            .and_then(Value::as_str)
            .map(str::to_string);
        add(id, None, format!("meta.trailers[{i}].source"));
    }
    out
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RawHints {
    default_video_id: Option<String>,
}

#[derive(Deserialize)]
struct RawVideo {
    id: Option<Value>,
    title: Option<Value>,
    /// Some addons send the episode's name here instead of in `title` (decision 053).
    name: Option<Value>,
    released: Option<Value>,
    season: Option<Value>,
    episode: Option<Value>,
    thumbnail: Option<Value>,
    overview: Option<Value>,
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

/// A list of names; a single string is taken as a list of one (addons do both).
fn names(raw: Option<Value>, path: &str, warnings: &mut Vec<Warning>) -> Vec<String> {
    match raw {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::String(one)) => vec![one],
        Some(Value::Array(items)) => items
            .into_iter()
            .enumerate()
            .filter_map(|(i, item)| text(Some(item), &format!("{path}[{i}]"), warnings))
            .collect(),
        Some(_) => {
            warnings.push(Warning::new(path, "expected a list of names"));
            Vec::new()
        }
    }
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

        // Without an id an episode cannot be played: skip it.
        let Some(id) = text(item.id, &format!("{path}.id"), warnings) else {
            warnings.push(Warning::new(path, "missing `id`, episode skipped"));
            continue;
        };
        // `title` as documented, else `name`; blank text counts as missing.
        let named = |raw: Option<Value>, field: &str, warnings: &mut Vec<Warning>| {
            text(raw, &format!("{path}.{field}"), warnings).filter(|t| !t.trim().is_empty())
        };
        let title = named(item.title, "title", warnings)
            .or_else(|| named(item.name, "name", warnings))
            .unwrap_or_else(|| id.clone());
        let mut entry = VideoEntry::new(id, title);
        entry.season = number(item.season, &format!("{path}.season"), warnings);
        entry.episode = number(item.episode, &format!("{path}.episode"), warnings);
        let released = text(item.released, &format!("{path}.released"), warnings);
        entry.released = date(released, &format!("{path}.released"), warnings);
        let thumbnail = text(item.thumbnail, &format!("{path}.thumbnail"), warnings);
        entry.thumbnail = image_url(thumbnail, &format!("{path}.thumbnail"), warnings);
        entry.overview = text(item.overview, &format!("{path}.overview"), warnings);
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

    let id = text(raw.id, "meta.id", &mut warnings);
    let name = text(raw.name, "meta.name", &mut warnings);
    let Some(id) = id else {
        return Err(ResponseError::MissingField("meta.id".to_string()));
    };
    let Some(name) = name else {
        return Err(ResponseError::MissingField("meta.name".to_string()));
    };
    let content_type = text(raw.content_type, "meta.type", &mut warnings)
        .map(ContentType::new)
        .unwrap_or_else(|| fallback_type.clone());
    let hints: RawHints = lenient(raw.behavior_hints, "meta.behaviorHints", &mut warnings);
    let raw_videos: Vec<Value> = lenient(raw.videos, "meta.videos", &mut warnings);

    let media = MediaRef::new(content_type, id);
    let mut details = MediaDetails::new(media, name, provider.clone());
    details.description = text(raw.description, "meta.description", &mut warnings);
    let poster = text(raw.poster, "meta.poster", &mut warnings);
    details.poster = image_url(poster, "meta.poster", &mut warnings);
    let background = text(raw.background, "meta.background", &mut warnings);
    details.background = image_url(background, "meta.background", &mut warnings);
    let logo = text(raw.logo, "meta.logo", &mut warnings);
    details.logo = image_url(logo, "meta.logo", &mut warnings);
    details.genres = names(raw.genres, "meta.genres", &mut warnings);
    details.runtime_text = text(raw.runtime, "meta.runtime", &mut warnings);
    let released = text(raw.released, "meta.released", &mut warnings);
    details.released = date(released, "meta.released", &mut warnings);
    details.rating_text = rating_text(raw.imdb_rating);
    details.cast = names(raw.cast, "meta.cast", &mut warnings);
    details.directors = names(raw.director, "meta.director", &mut warnings);
    details.default_video_id = hints.default_video_id;
    details.videos = parse_videos(raw_videos, &mut warnings);
    details.trailers = parse_trailers(raw.trailer_streams, raw.trailers, &mut warnings);

    Ok(Parsed::with_warnings(details, warnings))
}
