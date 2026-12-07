//! Response wire types and tolerant parsing into domain values.

use duckly_model::{
    ContentType, MediaPreview, MediaRef, Page, Parsed, PosterShape, ProviderId, Warning,
};
use serde::Deserialize;
use serde_json::Value;
use url::Url;

/// The whole response is unusable.
#[derive(Debug, thiserror::Error)]
pub enum ResponseError {
    /// Not JSON, or a required top-level key (e.g. `metas`) is missing.
    #[error("invalid payload: {0}")]
    InvalidPayload(#[from] serde_json::Error),
    /// A field the whole answer depends on is missing or unusable.
    #[error("invalid payload: `{0}` is missing or not text")]
    MissingField(String),
}

/// Text from a field that should be a string. Addons sometimes send numbers
/// (`"releaseInfo": 1999`, `"name": 1917`), so those are accepted too. Anything else is
/// a warning and the field is left out; the item itself survives.
pub(crate) fn text(raw: Option<Value>, path: &str, warnings: &mut Vec<Warning>) -> Option<String> {
    match raw? {
        Value::Null => None,
        Value::String(s) => Some(s),
        Value::Number(n) => Some(n.to_string()),
        other => {
            let kind = match other {
                Value::Bool(_) => "a boolean",
                Value::Array(_) => "a list",
                _ => "an object",
            };
            warnings.push(Warning::new(path, format!("expected text, got {kind}")));
            None
        }
    }
}

#[derive(Deserialize)]
struct RawCatalog {
    metas: Vec<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawPreview {
    id: Option<Value>,
    #[serde(rename = "type")]
    content_type: Option<Value>,
    name: Option<Value>,
    poster: Option<Value>,
    poster_shape: Option<Value>,
    release_info: Option<Value>,
}

/// Temporary stand-in for `UrlVetter`: only http and https images are accepted.
pub(crate) fn image_url(
    raw: Option<String>,
    path: &str,
    warnings: &mut Vec<Warning>,
) -> Option<Url> {
    let text = raw?;
    match Url::parse(&text) {
        Ok(url) if matches!(url.scheme(), "http" | "https") => Some(url),
        Ok(url) => {
            let message = format!("unsupported scheme `{}`", url.scheme());
            warnings.push(Warning::new(path, message));
            None
        }
        Err(e) => {
            warnings.push(Warning::new(path, format!("bad url: {e}")));
            None
        }
    }
}

fn poster_shape(raw: Option<&str>) -> Option<PosterShape> {
    match raw? {
        "poster" => Some(PosterShape::Poster),
        "square" => Some(PosterShape::Square),
        "landscape" => Some(PosterShape::Landscape),
        _ => None,
    }
}

/// Parses a catalog response requested at offset `skip`.
/// `fallback_type` is used for items that do not carry their own `type`.
pub fn parse_catalog(
    body: &[u8],
    provider: &ProviderId,
    fallback_type: &ContentType,
    skip: u32,
) -> Result<Parsed<Page<MediaPreview>>, ResponseError> {
    let raw: RawCatalog = serde_json::from_slice(body)?;
    let total = raw.metas.len();
    let mut warnings = Vec::new();
    let mut items = Vec::new();

    for (i, value) in raw.metas.into_iter().enumerate() {
        let path = format!("metas[{i}]");
        let item: RawPreview = match serde_json::from_value(value) {
            Ok(item) => item,
            Err(e) => {
                warnings.push(Warning::new(path, e.to_string()));
                continue;
            }
        };
        // `id` and `name` are what make an item; without them it is skipped.
        let id = text(item.id, &format!("{path}.id"), &mut warnings);
        let name = text(item.name, &format!("{path}.name"), &mut warnings);
        let (Some(id), Some(name)) = (id, name) else {
            warnings.push(Warning::new(path, "missing `id` or `name`, item skipped"));
            continue;
        };

        let poster_text = text(item.poster, &format!("{path}.poster"), &mut warnings);
        let poster = image_url(poster_text, &format!("{path}.poster"), &mut warnings);
        let shape = text(
            item.poster_shape,
            &format!("{path}.posterShape"),
            &mut warnings,
        );
        let year_text = text(
            item.release_info,
            &format!("{path}.releaseInfo"),
            &mut warnings,
        );
        let content_type = text(item.content_type, &format!("{path}.type"), &mut warnings)
            .map(ContentType::new)
            .unwrap_or_else(|| fallback_type.clone());

        items.push(MediaPreview {
            media: MediaRef::new(content_type, id),
            title: name,
            poster,
            poster_shape: poster_shape(shape.as_deref()),
            year_text,
            provider: provider.clone(),
        });
    }

    // Based on what the addon sent, not on what survived parsing.
    let next_skip = if total == 0 {
        None
    } else {
        Some(skip.saturating_add(u32::try_from(total).unwrap_or(u32::MAX)))
    };

    Ok(Parsed::with_warnings(Page { items, next_skip }, warnings))
}
