//! The HTTP port: how the core asks the network for a document.

use std::fmt;
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use url::Url;

use duckly_model::PolicyViolation;

use crate::TransportError;

const MIB: u64 = 1024 * 1024;

/// How much the destination is trusted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trust {
    /// A normal remote addon: https only, no private addresses.
    Remote,
    /// The user marked the addon as local (loopback or LAN).
    Local,
}

/// Size and time limits of one request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Largest accepted response body, in bytes.
    pub max_body: u64,
    /// Time allowed for connecting.
    pub connect: Duration,
    /// Time allowed for the whole request.
    pub total: Duration,
    /// How many redirects may be followed.
    pub max_redirects: u8,
}

impl Limits {
    /// Limits for a manifest: 1 MiB, 5 s.
    pub fn manifest() -> Self {
        Self {
            max_body: MIB,
            total: Duration::from_secs(5),
            ..Self::default()
        }
    }

    /// Limits for a catalog: 8 MiB, 8 s.
    pub fn catalog() -> Self {
        Self {
            max_body: 8 * MIB,
            ..Self::default()
        }
    }
}

impl Default for Limits {
    /// 2 MiB, 3 s to connect, 8 s in total, 3 redirects.
    fn default() -> Self {
        Self {
            max_body: 2 * MIB,
            connect: Duration::from_secs(3),
            total: Duration::from_secs(8),
            max_redirects: 3,
        }
    }
}

/// One GET request.
pub struct HttpRequest {
    /// Where to go. May contain secrets, so it is never printed.
    pub url: Url,
    /// Extra request headers.
    pub headers: Vec<(String, String)>,
    /// Size and time limits.
    pub limits: Limits,
    /// How much the destination is trusted.
    pub trust: Trust,
}

impl HttpRequest {
    /// A plain request to a remote address, without extra headers.
    pub fn get(url: Url, limits: Limits) -> Self {
        Self {
            url,
            headers: Vec::new(),
            limits,
            trust: Trust::Remote,
        }
    }
}

impl fmt::Debug for HttpRequest {
    /// Prints only scheme and host: the path may hold a token.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let origin = format!(
            "{}://{}",
            self.url.scheme(),
            self.url.host_str().unwrap_or("?")
        );
        f.debug_struct("HttpRequest")
            .field("origin", &origin)
            .field("headers", &self.headers.len())
            .field("limits", &self.limits)
            .field("trust", &self.trust)
            .finish()
    }
}

/// How long each phase took. A phase is `None` when it was not measured.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Timings {
    /// Name resolution.
    pub dns: Option<Duration>,
    /// Opening the connection.
    pub connect: Option<Duration>,
    /// TLS handshake.
    pub tls: Option<Duration>,
    /// Waiting for the first byte.
    pub first_byte: Option<Duration>,
    /// Reading the body.
    pub body: Option<Duration>,
}

/// A received response.
#[derive(Debug, Clone)]
pub struct HttpResponse {
    /// HTTP status code.
    pub status: u16,
    /// Response headers.
    pub headers: Vec<(String, String)>,
    /// Response body.
    pub body: Bytes,
    /// Phase timings.
    pub timings: Timings,
}

impl HttpResponse {
    /// Value of a header, ignoring case in the name.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// True for status 200-299.
    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

/// Fetches documents over HTTP.
#[async_trait]
pub trait HttpTransport: Send + Sync {
    /// Sends a GET request. A non-2xx status is still `Ok`: the caller decides what it means.
    ///
    /// Must be cancel-safe: the future may be dropped at any `.await` point.
    async fn get(&self, req: HttpRequest) -> Result<HttpResponse, TransportError>;
}

/// What a URL is going to be used for; decides which schemes are allowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    /// A request to an addon (manifest, catalog, meta, stream list, subtitles list).
    Addon,
    /// A stream the player will open.
    Stream,
    /// A subtitle file or an image.
    Media,
    /// A BitTorrent tracker announced by an addon (`udp`, `http` or `https`).
    Tracker,
}

/// Where and why a URL is checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VetContext {
    /// How much the source is trusted.
    pub trust: Trust,
    /// What the URL is for.
    pub purpose: Purpose,
}

/// DNS check for connections the engine does not make itself, such as the announces a
/// BitTorrent library sends to trackers (decision 042). The `HttpTransport` checks its
/// own connections.
#[async_trait]
pub trait HostCheck: Send + Sync {
    /// `true` only when `host` resolves and every address is public (not loopback,
    /// private, link-local, unique-local, multicast or reserved).
    async fn is_public(&self, host: &str) -> bool;
}

/// Pure URL checks (scheme allowlist, literal-IP and hostname rules).
/// DNS and connect-time checks live in the `HttpTransport`.
pub trait UrlVetter: Send + Sync {
    /// `Ok` when the URL may be used in this context.
    fn vet(&self, url: &Url, ctx: VetContext) -> Result<(), PolicyViolation>;
}
