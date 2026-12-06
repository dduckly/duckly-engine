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
}

#[derive(Deserialize)]
struct RawCatalog {
    metas: Vec<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawPreview {
    id: String,
    #[serde(rename = "type")]
    content_type: Option<String>,
    name: String,
    poster: Option<String>,
    poster_shape: Option<String>,
    release_info: Option<String>,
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

        let poster = image_url(item.poster, &format!("{path}.poster"), &mut warnings);
        let content_type = item
            .content_type
            .as_deref()
            .map(ContentType::new)
            .unwrap_or_else(|| fallback_type.clone());

        items.push(MediaPreview {
            media: MediaRef::new(content_type, item.id),
            title: item.name,
            poster,
            poster_shape: poster_shape(item.poster_shape.as_deref()),
            year_text: item.release_info,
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
