//! Parser for the Stremio `subtitles` resource.

use duckly_model::{LangTag, Parsed, ProviderId, SubOrigin, SubtitleCandidate, Warning};
use serde::Deserialize;
use serde_json::Value;
use url::Url;

use crate::lang::normalize_lang;
use crate::responses::ResponseError;

#[derive(Deserialize)]
struct SubtitlesResponse {
    subtitles: Vec<Value>,
}

#[derive(Deserialize)]
struct WireSubtitle {
    url: String,
    lang: Option<String>,
}

/// Parses a `{"subtitles": [...]}` response body.
pub fn parse_subtitles(
    body: &[u8],
    provider: &ProviderId,
) -> Result<Parsed<Vec<SubtitleCandidate>>, ResponseError> {
    let response: SubtitlesResponse = serde_json::from_slice(body)?;
    let mut warnings = Vec::new();
    let items = parse_subtitle_items(
        response.subtitles,
        provider,
        "subtitles",
        false,
        &mut warnings,
    );
    Ok(Parsed::with_warnings(items, warnings))
}

/// Parses subtitle objects one by one; a bad item becomes a warning, never an error.
/// `embedded` = the list came from inside a stream object (`SubOrigin::EmbeddedInStream`).
pub(crate) fn parse_subtitle_items(
    items: Vec<Value>,
    provider: &ProviderId,
    path: &str,
    embedded: bool,
    warnings: &mut Vec<Warning>,
) -> Vec<SubtitleCandidate> {
    let mut out = Vec::new();

    for (i, item) in items.into_iter().enumerate() {
        let item_path = format!("{path}[{i}]");

        let wire: WireSubtitle = match serde_json::from_value(item) {
            Ok(w) => w,
            Err(e) => {
                warnings.push(Warning {
                    path: item_path,
                    message: format!("malformed subtitle: {e}"),
                });
                continue;
            }
        };

        let Some(url) = subtitle_url(&wire.url) else {
            warnings.push(Warning {
                path: item_path,
                message: format!("unsupported subtitle url scheme: {}", wire.url),
            });
            continue;
        };

        let lang = match wire.lang.as_deref() {
            Some(l) if !l.trim().is_empty() => normalize_lang(l),
            _ => {
                warnings.push(Warning {
                    path: item_path,
                    message: "missing lang, using \"und\"".to_string(),
                });
                LangTag::new("und")
            }
        };

        let origin = if embedded {
            SubOrigin::EmbeddedInStream
        } else {
            SubOrigin::Provider
        };
        out.push(SubtitleCandidate {
            url,
            lang,
            origin,
            provider: Some(provider.clone()),
        });
    }

    out
}

/// Reads the optional `subtitles` array of a raw stream object.
/// `path` is the stream's own path, e.g. `streams[2]`.
pub(crate) fn parse_embedded_subtitles(
    stream: &Value,
    provider: &ProviderId,
    path: &str,
    warnings: &mut Vec<Warning>,
) -> Vec<SubtitleCandidate> {
    match stream.get("subtitles") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => parse_subtitle_items(
            items.clone(),
            provider,
            &format!("{path}.subtitles"),
            true,
            warnings,
        ),
        Some(_) => {
            warnings.push(Warning {
                path: format!("{path}.subtitles"),
                message: "expected an array of subtitles".to_string(),
            });
            Vec::new()
        }
    }
}

/// Temporary check (like `image_url`): only http/https. Replaced by `UrlVetter` in Layer 6.
fn subtitle_url(raw: &str) -> Option<Url> {
    let url = Url::parse(raw.trim()).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}
