//! `ReqwestTransport`: the real `HttpTransport`.
//!
//! Defense in layers: the URL is vetted before sending, every redirect hop is vetted and
//! counted, and for remote addons the DNS resolver drops private addresses, so a public
//! name that points at `127.0.0.1` cannot reach the local network either.

use std::error::Error as StdError;
use std::fmt;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use bytes::{Bytes, BytesMut};
use duckly_model::{NetErrorKind, Phase, PolicyViolation};
use duckly_ports::{
    HttpRequest, HttpResponse, HttpTransport, Purpose, Timings, TransportError, Trust, UrlVetter,
    VetContext,
};
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::header::{HeaderName, HeaderValue};
use reqwest::redirect::{Attempt, Policy};

use crate::{DefaultUrlVetter, is_blocked_ip};

/// Settings that apply to every request.
#[derive(Debug, Clone)]
pub struct NetConfig {
    /// Time allowed for connecting (DNS + TCP + TLS).
    pub connect_timeout: Duration,
    /// Redirects followed at most.
    pub max_redirects: usize,
    /// Sent as `User-Agent` unless the request sets its own.
    pub user_agent: String,
}

impl Default for NetConfig {
    fn default() -> Self {
        Self {
            connect_timeout: Duration::from_secs(3),
            max_redirects: 3,
            user_agent: format!("duckly/{}", env!("CARGO_PKG_VERSION")),
        }
    }
}

/// The HTTP client could not be built (for example, TLS could not be set up).
#[derive(Debug)]
pub struct NetSetupError(String);

impl fmt::Display for NetSetupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "could not set up the HTTP client: {}", self.0)
    }
}

impl StdError for NetSetupError {}

/// Marker put into reqwest's error chain, so the reason survives until `classify`.
#[derive(Debug)]
struct Blocked(PolicyViolation);

impl fmt::Display for Blocked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "blocked by policy: {:?}", self.0)
    }
}

impl StdError for Blocked {}

/// Keeps only public addresses; none left means the name points inside.
fn public_only(addrs: impl Iterator<Item = SocketAddr>) -> Result<Vec<SocketAddr>, Blocked> {
    let public: Vec<SocketAddr> = addrs.filter(|a| !is_blocked_ip(a.ip())).collect();
    if public.is_empty() {
        Err(Blocked(PolicyViolation::PrivateAddress))
    } else {
        Ok(public)
    }
}

/// System DNS, then `public_only`. Used for remote addons.
struct PublicOnlyResolver;

impl Resolve for PublicOnlyResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move {
            let found = tokio::net::lookup_host((host.as_str(), 0)).await?;
            let public = public_only(found)?;
            let addrs: Addrs = Box::new(public.into_iter());
            Ok(addrs)
        })
    }
}

fn redirect_policy(max: usize, trust: Trust) -> Policy {
    Policy::custom(move |attempt: Attempt<'_>| {
        if attempt.previous().len() > max {
            return attempt.error(Blocked(PolicyViolation::TooManyRedirects));
        }
        let was_https = attempt
            .previous()
            .last()
            .is_some_and(|prev| prev.scheme() == "https");
        if was_https && attempt.url().scheme() != "https" {
            return attempt.error(Blocked(PolicyViolation::SchemeDowngrade));
        }
        let ctx = VetContext {
            trust,
            purpose: Purpose::Addon,
        };
        match DefaultUrlVetter.vet(attempt.url(), ctx) {
            Ok(()) => attempt.follow(),
            Err(violation) => attempt.error(Blocked(violation)),
        }
    })
}

/// Request headers an addon may set; everything else is dropped.
fn header_allowed(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    matches!(
        name.as_str(),
        "user-agent" | "referer" | "origin" | "cookie" | "accept"
    ) || name.starts_with("accept-")
}

/// The violation hidden in an error chain, if any.
fn blocked_in(err: &(dyn StdError + 'static)) -> Option<PolicyViolation> {
    let mut current: Option<&(dyn StdError + 'static)> = Some(err);
    while let Some(e) = current {
        if let Some(Blocked(violation)) = e.downcast_ref::<Blocked>() {
            return Some(*violation);
        }
        current = e.source();
    }
    None
}

/// Lowercase text of the causes (never the top error: it carries the URL).
fn causes(err: &reqwest::Error) -> String {
    let mut text = String::new();
    let mut current = err.source();
    while let Some(e) = current {
        text.push_str(&e.to_string().to_lowercase());
        text.push(' ');
        current = e.source();
    }
    text
}

/// Maps a reqwest error to a URL-free `TransportError`.
fn classify(err: &reqwest::Error, phase: Phase) -> TransportError {
    if let Some(violation) = blocked_in(err) {
        return TransportError::Blocked(violation);
    }
    if err.is_timeout() {
        let phase = if err.is_connect() {
            Phase::Connect
        } else {
            phase
        };
        return TransportError::Timeout(phase);
    }
    if err.is_redirect() {
        return TransportError::Blocked(PolicyViolation::TooManyRedirects);
    }
    let text = causes(err);
    if err.is_connect() {
        let kind = if text.contains("dns") || text.contains("lookup") || text.contains("resolve") {
            NetErrorKind::Dns
        } else if text.contains("tls") || text.contains("certificate") {
            NetErrorKind::Tls
        } else {
            NetErrorKind::Connect
        };
        return TransportError::Network(kind);
    }
    TransportError::Network(NetErrorKind::Reset)
}

/// The real HTTP transport: one client for remote addons, one for user-flagged local ones.
#[derive(Debug, Clone)]
pub struct ReqwestTransport {
    remote: reqwest::Client,
    local: reqwest::Client,
}

impl ReqwestTransport {
    /// Builds both clients.
    pub fn new(cfg: NetConfig) -> Result<Self, NetSetupError> {
        let setup = |e: reqwest::Error| NetSetupError(causes(&e));
        let remote = reqwest::Client::builder()
            .user_agent(cfg.user_agent.clone())
            .connect_timeout(cfg.connect_timeout)
            .redirect(redirect_policy(cfg.max_redirects, Trust::Remote))
            .dns_resolver(Arc::new(PublicOnlyResolver))
            .https_only(true)
            .build()
            .map_err(setup)?;
        let local = reqwest::Client::builder()
            .user_agent(cfg.user_agent)
            .connect_timeout(cfg.connect_timeout)
            .redirect(redirect_policy(cfg.max_redirects, Trust::Local))
            .build()
            .map_err(setup)?;
        Ok(Self { remote, local })
    }
}

fn too_large(limit: u64) -> TransportError {
    TransportError::TooLarge { limit }
}

#[async_trait]
impl HttpTransport for ReqwestTransport {
    async fn get(&self, req: HttpRequest) -> Result<HttpResponse, TransportError> {
        let ctx = VetContext {
            trust: req.trust,
            purpose: Purpose::Addon,
        };
        DefaultUrlVetter
            .vet(&req.url, ctx)
            .map_err(TransportError::Blocked)?;
        let client = match req.trust {
            Trust::Remote => &self.remote,
            Trust::Local => &self.local,
        };
        let limit = req.limits.max_body;

        let mut builder = client.get(req.url).timeout(req.limits.total);
        for (name, value) in &req.headers {
            if !header_allowed(name) {
                continue;
            }
            let parsed = (
                HeaderName::from_bytes(name.as_bytes()),
                HeaderValue::from_str(value),
            );
            if let (Ok(name), Ok(value)) = parsed {
                builder = builder.header(name, value);
            }
        }

        let started = Instant::now();
        let mut resp = builder
            .send()
            .await
            .map_err(|e| classify(&e, Phase::FirstByte))?;
        let first_byte = started.elapsed();
        if resp.content_length().is_some_and(|len| len > limit) {
            return Err(too_large(limit));
        }
        let status = resp.status().as_u16();
        let headers = resp
            .headers()
            .iter()
            .filter_map(|(k, v)| Some((k.as_str().to_string(), v.to_str().ok()?.to_string())))
            .collect();

        // Read chunk by chunk and stop as soon as the limit is passed.
        let mut body = BytesMut::new();
        while let Some(chunk) = resp.chunk().await.map_err(|e| classify(&e, Phase::Body))? {
            let size = u64::try_from(body.len().saturating_add(chunk.len())).unwrap_or(u64::MAX);
            if size > limit {
                return Err(too_large(limit));
            }
            body.extend_from_slice(&chunk);
        }
        let body: Bytes = body.freeze();

        Ok(HttpResponse {
            status,
            headers,
            body,
            timings: Timings {
                first_byte: Some(first_byte),
                body: Some(started.elapsed().saturating_sub(first_byte)),
                ..Timings::default()
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use duckly_model::Url;
    use duckly_ports::Limits;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /// A tiny HTTP/1.1 server with canned answers, on 127.0.0.1.
    async fn server() -> Option<SocketAddr> {
        let listener = TcpListener::bind("127.0.0.1:0").await.ok()?;
        let addr = listener.local_addr().ok()?;
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = vec![0_u8; 4096];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    let request =
                        String::from_utf8_lossy(buf.get(..n).unwrap_or_default()).to_string();
                    let path = request.split_whitespace().nth(1).unwrap_or("/").to_string();
                    let big = "x".repeat(2048);
                    let response = match path.as_str() {
                        "/ok" => "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}".to_string(),
                        "/missing" => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_string(),
                        "/big" => format!("HTTP/1.1 200 OK\r\nContent-Length: 2048\r\n\r\n{big}"),
                        "/big-unknown" => format!("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{big}"),
                        "/slow" => {
                            tokio::time::sleep(Duration::from_secs(3)).await;
                            "HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n".to_string()
                        }
                        p if p.starts_with("/r/") => {
                            let n: u32 = p.trim_start_matches("/r/").parse().unwrap_or(0);
                            format!("HTTP/1.1 302 Found\r\nLocation: /r/{}\r\nContent-Length: 0\r\n\r\n", n + 1)
                        }
                        _ => "HTTP/1.1 500 Oops\r\nContent-Length: 0\r\n\r\n".to_string(),
                    };
                    let _ = socket.write_all(response.as_bytes()).await;
                    let _ = socket.shutdown().await;
                });
            }
        });
        Some(addr)
    }

    fn request(addr: SocketAddr, path: &str, trust: Trust) -> HttpRequest {
        let url = Url::parse(&format!("http://{addr}{path}")).expect("url");
        let limits = Limits {
            max_body: 1024,
            total: Duration::from_millis(800),
            ..Limits::default()
        };
        HttpRequest {
            url,
            headers: vec![("X-Evil".to_string(), "1".to_string())],
            limits,
            trust,
        }
    }

    async fn get(path: &str, trust: Trust) -> Result<HttpResponse, TransportError> {
        let addr = server().await.expect("test server");
        let transport = ReqwestTransport::new(NetConfig::default()).expect("client");
        transport.get(request(addr, path, trust)).await
    }

    #[tokio::test]
    async fn local_ok_and_status() {
        let ok = get("/ok", Trust::Local).await.expect("ok");
        assert_eq!((ok.status, ok.body.as_ref()), (200, b"{}".as_slice()));
        assert!(ok.timings.first_byte.is_some());
        let missing = get("/missing", Trust::Local)
            .await
            .expect("a 404 is still a response");
        assert_eq!(missing.status, 404);
    }

    #[tokio::test]
    async fn body_limit_with_and_without_length() {
        for path in ["/big", "/big-unknown"] {
            let result = get(path, Trust::Local).await;
            assert!(
                matches!(result, Err(TransportError::TooLarge { limit: 1024 })),
                "{path}"
            );
        }
    }

    #[tokio::test]
    async fn too_many_redirects() {
        let result = get("/r/0", Trust::Local).await;
        assert_eq!(
            result.err(),
            Some(TransportError::Blocked(PolicyViolation::TooManyRedirects))
        );
    }

    #[tokio::test]
    async fn slow_server_times_out() {
        let result = get("/slow", Trust::Local).await;
        assert!(
            matches!(result, Err(TransportError::Timeout(_))),
            "{result:?}"
        );
    }

    #[tokio::test]
    async fn remote_cannot_reach_loopback() {
        let result = get("/ok", Trust::Remote).await;
        assert!(
            matches!(result, Err(TransportError::Blocked(_))),
            "{result:?}"
        );
    }

    #[test]
    fn resolver_drops_private_addresses() {
        let addr = |s: &str| s.parse::<SocketAddr>().expect("addr");
        let mixed = [addr("10.0.0.1:0"), addr("93.184.216.34:0")];
        assert_eq!(
            public_only(mixed.into_iter()).ok(),
            Some(vec![addr("93.184.216.34:0")])
        );
        let private = [addr("127.0.0.1:0"), addr("[::1]:0")];
        assert!(public_only(private.into_iter()).is_err());
    }

    #[test]
    fn only_allowed_headers_pass() {
        assert!(header_allowed("User-Agent") && header_allowed("accept-language"));
        assert!(
            !header_allowed("Authorization")
                && !header_allowed("X-Evil")
                && !header_allowed("Host")
        );
    }
}
