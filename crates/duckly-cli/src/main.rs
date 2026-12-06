//! Developer CLI for duckly. For now a scratch pad that exercises the adapters.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use bytes::Bytes;
use duckly_model::{
    ContentType, Extras, MediaRef, Parsed, ProviderId, RequestId, SubtitleHints, VideoRef,
};
use duckly_ports::{
    HttpRequest, HttpResponse, HttpTransport, Limits, Provider, ProviderError, ProviderRequest,
    ProviderResponse, RequestCtx, Timings, TransportError,
};
use duckly_stremio::{StremioProvider, base_url, parse_manifest, to_descriptor};
use futures::executor::block_on;
use url::Url;

const MANIFEST: &str = r#"{
  "id": "org.example.addon", "version": "1.0.0", "name": "Example Addon",
  "resources": ["catalog", "meta", "stream", "subtitles"],
  "types": ["movie"], "idPrefixes": ["tt"],
  "catalogs": [
    { "type": "movie", "id": "top", "name": "Top Movies",
      "extra": [ { "name": "search" }, { "name": "skip" } ] },
    { "type": "movie", "id": "by-genre",
      "extra": [ { "name": "genre", "isRequired": true, "options": ["Drama", "Comedy"] } ] }
  ]
}"#;

const CATALOG: &str = r#"{ "metas": [
  { "id": "tt0000001", "type": "movie", "name": "Example Film" },
  { "id": "tt0000002", "type": "movie", "name": "Another Film" }
] }"#;

const META: &str = r#"{ "meta": { "id": "tt0000001", "type": "movie", "name": "Example Film" } }"#;

const STREAMS: &str = r#"{ "streams": [
  { "url": "https://example.invalid/v/1.mp4", "name": "Example 1080p" },
  { "url": "https://example.invalid/v/2.mp4", "name": "Example 720p" }
] }"#;

/// Answers from memory by path and counts how often it was called.
#[derive(Default)]
struct FakeTransport {
    calls: AtomicUsize,
}

#[async_trait]
impl HttpTransport for FakeTransport {
    async fn get(&self, req: HttpRequest) -> Result<HttpResponse, TransportError> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        let path = req.url.path();
        let json = "application/json";
        let (status, content_type, body) = if path.ends_with("/manifest.json") {
            (200, json, MANIFEST)
        } else if path.contains("/catalog/movie/top") {
            (200, json, CATALOG)
        } else if path.ends_with("/meta/movie/tt0000001.json") {
            (200, json, META)
        } else if path.ends_with("/meta/movie/tt0000009.json") {
            (200, "text/html", "<html>please log in</html>")
        } else if path.ends_with("/stream/movie/tt0000001.json") {
            (200, json, STREAMS)
        } else if path.ends_with("/stream/movie/tt0000002.json") {
            (503, json, "{}")
        } else {
            (404, json, "{}")
        };
        Ok(HttpResponse {
            status,
            headers: vec![("Content-Type".to_string(), content_type.to_string())],
            body: Bytes::from_static(body.as_bytes()),
            timings: Timings::default(),
        })
    }
}

fn describe(result: Result<Parsed<ProviderResponse>, ProviderError>) -> String {
    match result {
        Ok(parsed) => {
            let what = match &parsed.value {
                ProviderResponse::Catalog(page) => {
                    format!("{} items, next_skip={:?}", page.items.len(), page.next_skip)
                }
                ProviderResponse::Meta(details) => format!("\"{}\"", details.title),
                ProviderResponse::Streams(streams) => format!("{} streams", streams.len()),
                ProviderResponse::Subtitles(subs) => format!("{} subtitles", subs.len()),
                _ => "other response".to_string(),
            };
            format!("ok   {what} (warnings: {})", parsed.warnings.len())
        }
        Err(e) => format!(
            "fail {:?} | {e} | counts against health: {}",
            e.kind,
            e.kind.counts_against_health()
        ),
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let transport = Arc::new(FakeTransport::default());
    let manifest_url = "https://host.example.invalid/secret-token/manifest.json";

    // Install, by hand for now: fetch the manifest, parse it, build the descriptor.
    let request = HttpRequest::get(Url::parse(manifest_url)?, Limits::manifest());
    let response = block_on(transport.get(request))?;
    let manifest = parse_manifest(&response.body)?;
    let descriptor = to_descriptor(&manifest.value, ProviderId::new("stremio:example"));

    let provider: Arc<dyn Provider> = Arc::new(StremioProvider::new(
        descriptor,
        base_url(manifest_url)?,
        transport.clone(),
    ));
    println!("provider: {}", provider.descriptor().name);

    let movie = ContentType::movie();
    let catalog = |id: &str, extras: Extras| ProviderRequest::Catalog {
        content_type: movie.clone(),
        catalog_id: id.to_string(),
        extras,
    };
    let requests = [
        ("catalog top", catalog("top", Extras::default())),
        (
            "catalog search",
            catalog(
                "top",
                Extras {
                    search: Some("example".to_string()),
                    skip: Some(100),
                    ..Default::default()
                },
            ),
        ),
        ("catalog by-genre", catalog("by-genre", Extras::default())),
        (
            "meta",
            ProviderRequest::Meta(MediaRef::new(movie.clone(), "tt0000001")),
        ),
        (
            "meta html",
            ProviderRequest::Meta(MediaRef::new(movie.clone(), "tt0000009")),
        ),
        (
            "streams",
            ProviderRequest::Streams(VideoRef::new(movie.clone(), "tt0000001")),
        ),
        (
            "streams down",
            ProviderRequest::Streams(VideoRef::new(movie.clone(), "tt0000002")),
        ),
        (
            "subtitles",
            ProviderRequest::Subtitles {
                video: VideoRef::new(movie.clone(), "tt0000001"),
                hints: SubtitleHints {
                    filename: Some("Example.Film.1999.mkv".to_string()),
                    ..Default::default()
                },
            },
        ),
    ];

    for (i, (name, request)) in requests.into_iter().enumerate() {
        let ctx = RequestCtx {
            request_id: RequestId(u64::try_from(i).unwrap_or(u64::MAX)),
        };
        let result = block_on(provider.fetch(request, &ctx));
        println!("{name:<17} {}", describe(result));
    }

    println!(
        "transport calls: {}",
        transport.calls.load(Ordering::Relaxed)
    );
    Ok(())
}
