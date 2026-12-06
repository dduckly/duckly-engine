//! Stream response: wire types and tolerant parsing. Streams are never dropped.

use std::collections::BTreeMap;

use crate::manifest::lenient;
use crate::responses::ResponseError;
use crate::subtitles::parse_embedded_subtitles;
use duckly_model::{
    Parsed, ProviderId, StreamAttrs, StreamCandidate, StreamHints, StreamId, StreamSource,
    SubtitleCandidate, Warning,
};
use serde::Deserialize;
use serde_json::Value;
use url::Url;

#[derive(Deserialize)]
struct RawStreams {
    streams: Vec<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawStream {
    url: Option<String>,
    yt_id: Option<String>,
    info_hash: Option<String>,
    file_idx: Option<u32>,
    external_url: Option<String>,
    name: Option<String>,
    title: Option<String>,
    description: Option<String>,
    sources: Option<Value>,
    behavior_hints: Option<Value>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RawStreamHints {
    binge_group: Option<String>,
    not_web_ready: bool,
    video_hash: Option<String>,
    video_size: Option<u64>,
    filename: Option<String>,
    country_whitelist: Vec<String>,
    proxy_headers: Option<RawProxyHeaders>,
}

#[derive(Deserialize)]
struct RawProxyHeaders {
    #[serde(default)]
    request: BTreeMap<String, String>,
}

/// FNV-1a, 64 bit. Unlike `DefaultHasher` its result never changes between Rust versions.
pub(crate) fn fnv1a(parts: &[&str]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for part in parts {
        for byte in part.bytes().chain(std::iter::once(0xff)) {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    hash
}

fn stream_id(provider: &ProviderId, source: &StreamSource, raw_name: Option<&str>) -> StreamId {
    let key = match source {
        StreamSource::Url { url } | StreamSource::External { url } => url.as_str().to_string(),
        StreamSource::YouTube { video_id } => video_id.clone(),
        StreamSource::Torrent {
            info_hash,
            file_idx,
            ..
        } => format!("{info_hash}:{file_idx:?}"),
        StreamSource::Unknown(value) => value.to_string(),
        _ => String::new(),
    };
    let hash = fnv1a(&[
        provider.as_str(),
        source.label(),
        &key,
        raw_name.unwrap_or(""),
    ]);
    StreamId::new(format!("{hash:016x}"))
}

fn checked_url(text: &str, schemes: &[&str]) -> Result<Url, String> {
    let url = Url::parse(text).map_err(|e| format!("bad url: {e}"))?;
    if schemes.contains(&url.scheme()) {
        Ok(url)
    } else {
        Err(format!("unsupported scheme `{}`", url.scheme()))
    }
}

/// Picks the source in the order url, ytId, infoHash, externalUrl.
fn source_of(raw: &RawStream, path: &str, sources: Vec<String>) -> Result<StreamSource, Warning> {
    if let Some(text) = &raw.url {
        return checked_url(text, &["http", "https", "rtmp"])
            .map(|url| StreamSource::Url { url })
            .map_err(|m| Warning::new(format!("{path}.url"), m));
    }
    if let Some(video_id) = &raw.yt_id {
        return Ok(StreamSource::YouTube {
            video_id: video_id.clone(),
        });
    }
    if let Some(info_hash) = &raw.info_hash {
        return Ok(StreamSource::Torrent {
            info_hash: info_hash.clone(),
            file_idx: raw.file_idx,
            sources,
        });
    }
    if let Some(text) = &raw.external_url {
        return checked_url(text, &["http", "https"])
            .map(|url| StreamSource::External { url })
            .map_err(|m| Warning::new(format!("{path}.externalUrl"), m));
    }
    Err(Warning::new(
        path,
        "no source (`url`, `ytId`, `infoHash` or `externalUrl`)",
    ))
}

fn build(
    provider: &ProviderId,
    source: StreamSource,
    raw_name: Option<String>,
    raw_title: Option<String>,
    hints: StreamHints,
    embedded_subtitles: Vec<SubtitleCandidate>,
) -> StreamCandidate {
    StreamCandidate {
        id: stream_id(provider, &source, raw_name.as_deref()),
        provider: provider.clone(),
        source,
        raw_name,
        raw_title,
        attrs: StreamAttrs::default(),
        hints,
        embedded_subtitles,
    }
}

fn parse_one(
    value: Value,
    path: &str,
    provider: &ProviderId,
    warnings: &mut Vec<Warning>,
) -> StreamCandidate {
    let mut raw = match RawStream::deserialize(&value) {
        Ok(raw) => raw,
        Err(e) => {
            warnings.push(Warning::new(path, e.to_string()));
            let name = value
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_string);
            let subtitles = parse_embedded_subtitles(&value, provider, path, warnings);
            return build(
                provider,
                StreamSource::Unknown(value),
                name,
                None,
                StreamHints::default(),
                subtitles,
            );
        }
    };

    // Must come before `value` can be moved into `Unknown` below.
    let embedded_subtitles = parse_embedded_subtitles(&value, provider, path, warnings);
    let sources: Vec<String> = lenient(raw.sources.take(), &format!("{path}.sources"), warnings);
    let source = match source_of(&raw, path, sources) {
        Ok(source) => source,
        Err(warning) => {
            warnings.push(warning);
            StreamSource::Unknown(value)
        }
    };

    let h: RawStreamHints = lenient(
        raw.behavior_hints.take(),
        &format!("{path}.behaviorHints"),
        warnings,
    );
    // Proxy headers only make sense for direct url streams.
    let proxy_request_headers: Vec<(String, String)> = match (&source, h.proxy_headers) {
        (StreamSource::Url { .. }, Some(p)) => p.request.into_iter().collect(),
        _ => Vec::new(),
    };
    let hints = StreamHints {
        binge_group: h.binge_group,
        not_web_ready: h.not_web_ready,
        proxy_request_headers,
        video_hash: h.video_hash,
        video_size: h.video_size,
        filename: h.filename,
        country_whitelist: h.country_whitelist,
    };

    // `description` is the newer name for `title`, so it wins.
    build(
        provider,
        source,
        raw.name,
        raw.description.or(raw.title),
        hints,
        embedded_subtitles,
    )
}

/// Parses a stream response. Every item becomes a candidate; unclear ones are `Unknown`.
pub fn parse_streams(
    body: &[u8],
    provider: &ProviderId,
) -> Result<Parsed<Vec<StreamCandidate>>, ResponseError> {
    let raw: RawStreams = serde_json::from_slice(body)?;
    let mut warnings = Vec::new();
    let mut items = Vec::new();

    for (i, value) in raw.streams.into_iter().enumerate() {
        let path = format!("streams[{i}]");
        items.push(parse_one(value, &path, provider, &mut warnings));
    }

    Ok(Parsed::with_warnings(items, warnings))
}
