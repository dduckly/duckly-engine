//! `StremioProvider`: a Stremio addon behind the `Provider` port.
//!
//! One port call surrounded by three pure steps:
//! plan the request, check the HTTP answer, parse the body into domain values.

use std::sync::Arc;

use async_trait::async_trait;
use duckly_model::{FailureKind, Parsed, ProviderDescriptor};
use duckly_ports::{
    HttpRequest, HttpResponse, HttpTransport, Limits, Provider, ProviderError, ProviderRequest,
    ProviderResponse, RequestCtx, Trust,
};
use url::Url;

use crate::{
    BuildError, ResponseError, catalog_url, meta_url, parse_catalog, parse_meta, parse_streams,
    parse_subtitles, stream_url, subtitles_url,
};

/// A Stremio addon reached over HTTP.
pub struct StremioProvider {
    descriptor: ProviderDescriptor,
    base: Url,
    http: Arc<dyn HttpTransport>,
}

impl StremioProvider {
    /// Creates a provider from its descriptor, the addon base URL and a transport.
    pub fn new(descriptor: ProviderDescriptor, base: Url, http: Arc<dyn HttpTransport>) -> Self {
        Self {
            descriptor,
            base,
            http,
        }
    }

    fn trust(&self) -> Trust {
        if self.descriptor.flags.is_local {
            Trust::Local
        } else {
            Trust::Remote
        }
    }
}

fn invalid_request(path: &str, detail: impl Into<String>) -> ProviderError {
    ProviderError::new(
        FailureKind::InvalidRequest {
            path: path.to_string(),
        },
        detail,
    )
}

/// Never includes the URL: `BuildError` messages only name the extra or the parse problem.
fn build_error(error: BuildError) -> ProviderError {
    let path = match &error {
        BuildError::MissingExtra(name) => format!("extras.{name}"),
        BuildError::InvalidOption { extra, .. } => format!("extras.{extra}"),
        BuildError::BadUrl(_) => "url".to_string(),
    };
    invalid_request(&path, error.to_string())
}

fn payload_error(error: ResponseError) -> ProviderError {
    let path = match &error {
        ResponseError::MissingField(path) => path.clone(),
        _ => "$".to_string(),
    };
    ProviderError::new(FailureKind::InvalidPayload { path }, error.to_string())
}

/// Step 1 (pure): which URL and which limits a request needs.
fn plan(
    descriptor: &ProviderDescriptor,
    base: &Url,
    req: &ProviderRequest,
) -> Result<(Url, Limits), ProviderError> {
    let (url, limits) = match req {
        ProviderRequest::Catalog {
            content_type,
            catalog_id,
            extras,
        } => {
            let catalog = descriptor
                .catalogs
                .iter()
                .find(|c| c.catalog_id == *catalog_id && c.content_type == *content_type)
                .ok_or_else(|| invalid_request("catalog_id", "the addon has no such catalog"))?;
            (catalog_url(base, catalog, extras), Limits::catalog())
        }
        ProviderRequest::Meta(media) => (meta_url(base, media), Limits::default()),
        ProviderRequest::Streams(video) => (stream_url(base, video), Limits::default()),
        ProviderRequest::Subtitles { video, hints } => {
            (subtitles_url(base, video, hints), Limits::default())
        }
        _ => return Err(invalid_request("request", "request kind not supported yet")),
    };
    let url = url.map_err(build_error)?;
    Ok((url, limits))
}

/// Step 3 (pure): is this a usable answer at all?
fn check_response(resp: &HttpResponse) -> Result<(), ProviderError> {
    if !resp.is_success() {
        return Err(ProviderError::new(
            FailureKind::HttpStatus(resp.status),
            format!("http status {}", resp.status),
        ));
    }
    // Addons are sloppy with Content-Type, so only an HTML page is rejected
    // (typical for captive portals and error pages).
    let content_type = resp.header("content-type").unwrap_or("");
    if content_type.to_ascii_lowercase().contains("html") {
        return Err(ProviderError::new(
            FailureKind::InvalidPayload {
                path: "content-type".to_string(),
            },
            format!("expected JSON, got `{content_type}`"),
        ));
    }
    Ok(())
}

/// Step 4 (pure): the request tells which parser to use.
fn parse_response(
    req: &ProviderRequest,
    body: &[u8],
    descriptor: &ProviderDescriptor,
) -> Result<Parsed<ProviderResponse>, ProviderError> {
    let provider = &descriptor.id;
    let parsed = match req {
        ProviderRequest::Catalog {
            content_type,
            extras,
            ..
        } => parse_catalog(body, provider, content_type, extras.skip.unwrap_or(0))
            .map(|p| p.map(ProviderResponse::Catalog)),
        ProviderRequest::Meta(media) => parse_meta(body, provider, &media.content_type)
            .map(|p| p.map(|details| ProviderResponse::Meta(Box::new(details)))),
        ProviderRequest::Streams(_) => {
            parse_streams(body, provider).map(|p| p.map(ProviderResponse::Streams))
        }
        ProviderRequest::Subtitles { .. } => {
            parse_subtitles(body, provider).map(|p| p.map(ProviderResponse::Subtitles))
        }
        _ => return Err(invalid_request("request", "request kind not supported yet")),
    };
    parsed.map_err(payload_error)
}

#[async_trait]
impl Provider for StremioProvider {
    fn descriptor(&self) -> &ProviderDescriptor {
        &self.descriptor
    }

    /// Cancel-safe: nothing is changed before or after the single `.await`.
    async fn fetch(
        &self,
        req: ProviderRequest,
        _ctx: &RequestCtx,
    ) -> Result<Parsed<ProviderResponse>, ProviderError> {
        let (url, limits) = plan(&self.descriptor, &self.base, &req)?;
        let http_req = HttpRequest {
            url,
            headers: Vec::new(),
            limits,
            trust: self.trust(),
        };
        // Step 2: the only I/O. `?` turns a TransportError into a ProviderError.
        let resp = self.http.get(http_req).await?;
        check_response(&resp)?;
        parse_response(&req, &resp.body, &self.descriptor)
    }
}
