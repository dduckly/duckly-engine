//! Building request URLs from a base URL and domain values.

use std::collections::BTreeMap;

use duckly_model::{CatalogDescriptor, ContentType, Extras, MediaRef, SubtitleHints, VideoRef};
use url::Url;

/// A request could not be built.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum BuildError {
    /// The base URL (or the built URL) is not a valid URL.
    #[error("invalid url: {0}")]
    BadUrl(#[from] url::ParseError),
    /// The catalog requires an extra that was not given.
    #[error("required extra `{0}` is missing")]
    MissingExtra(String),
    /// The value is not among the options the catalog declares.
    #[error("value `{value}` is not an allowed option for `{extra}`")]
    InvalidOption {
        /// Name of the extra.
        extra: String,
        /// The rejected value.
        value: String,
    },
}

/// Percent-encodes everything except unreserved characters
/// (and `:` when `keep_colon` is set, for path segments).
fn encode(input: &str, keep_colon: bool) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        let plain = byte.is_ascii_alphanumeric()
            || matches!(byte, b'-' | b'.' | b'_' | b'~')
            || (keep_colon && byte == b':');
        if plain {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Value of an extra by name, as text.
fn value_of(extras: &Extras, name: &str) -> Option<String> {
    match name {
        "search" => extras.search.clone(),
        "genre" => extras.genre.clone(),
        "skip" => extras.skip.map(|n| n.to_string()),
        other => extras.other.get(other).cloned(),
    }
}

/// Encodes extras as `key=value` pairs joined by `&`, keys in alphabetical order.
/// Returns `None` when there is nothing to send.
pub fn encode_extras(extras: &Extras) -> Option<String> {
    let mut pairs: BTreeMap<&str, String> = BTreeMap::new();
    for name in ["search", "genre", "skip"] {
        if let Some(value) = value_of(extras, name) {
            pairs.insert(name, value);
        }
    }
    for (key, value) in &extras.other {
        pairs.insert(key.as_str(), value.clone());
    }

    if pairs.is_empty() {
        return None;
    }
    let joined: Vec<String> = pairs
        .iter()
        .map(|(key, value)| format!("{}={}", encode(key, false), encode(value, false)))
        .collect();
    Some(joined.join("&"))
}

/// Checks the extras against what the catalog declares.
fn validate(catalog: &CatalogDescriptor, extras: &Extras) -> Result<(), BuildError> {
    for def in &catalog.extras {
        match value_of(extras, &def.name) {
            None if def.required => return Err(BuildError::MissingExtra(def.name.clone())),
            Some(value) if !def.options.is_empty() && !def.options.contains(&value) => {
                return Err(BuildError::InvalidOption {
                    extra: def.name.clone(),
                    value,
                });
            }
            _ => {}
        }
    }
    Ok(())
}

/// The base URL is the manifest URL without the trailing `/manifest.json`.
pub fn base_url(manifest_url: &str) -> Result<Url, BuildError> {
    let trimmed = manifest_url
        .strip_suffix("/manifest.json")
        .unwrap_or(manifest_url);
    Ok(Url::parse(trimmed)?)
}

fn resource_url(
    base: &Url,
    resource: &str,
    content_type: &ContentType,
    id: &str,
    extra: Option<String>,
) -> Result<Url, BuildError> {
    let base = base.as_str().trim_end_matches('/');
    let mut text = format!(
        "{base}/{resource}/{}/{}",
        encode(content_type.as_str(), true),
        encode(id, true)
    );
    if let Some(extra) = extra {
        text.push('/');
        text.push_str(&extra);
    }
    text.push_str(".json");
    Ok(Url::parse(&text)?)
}

/// URL of a catalog request. Fails if the extras do not fit the catalog.
pub fn catalog_url(
    base: &Url,
    catalog: &CatalogDescriptor,
    extras: &Extras,
) -> Result<Url, BuildError> {
    validate(catalog, extras)?;
    resource_url(
        base,
        "catalog",
        &catalog.content_type,
        &catalog.catalog_id,
        encode_extras(extras),
    )
}

/// URL of a meta request.
pub fn meta_url(base: &Url, media: &MediaRef) -> Result<Url, BuildError> {
    resource_url(base, "meta", &media.content_type, &media.id, None)
}

/// URL of a stream request. For episodes pass the video id (`tt0108778:1:1`).
pub fn stream_url(base: &Url, video: &VideoRef) -> Result<Url, BuildError> {
    resource_url(base, "stream", &video.content_type, &video.id, None)
}

/// URL of a subtitles request. Hints become extras (`filename`, `videoHash`, `videoSize`).
pub fn subtitles_url(
    base: &Url,
    video: &VideoRef,
    hints: &SubtitleHints,
) -> Result<Url, BuildError> {
    let mut extras = Extras::default();
    if let Some(hash) = &hints.video_hash {
        extras.other.insert("videoHash".to_string(), hash.clone());
    }
    if let Some(size) = hints.video_size {
        extras
            .other
            .insert("videoSize".to_string(), size.to_string());
    }
    if let Some(name) = &hints.filename {
        extras.other.insert("filename".to_string(), name.clone());
    }
    resource_url(
        base,
        "subtitles",
        &video.content_type,
        &video.id,
        encode_extras(&extras),
    )
}
