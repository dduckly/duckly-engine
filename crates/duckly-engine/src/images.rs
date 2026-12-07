//! Poster and background images for front ends: fetched through the same transport and
//! security rules as addon requests, checked to be images, kept in a small memory cache.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use duckly_model::Url;
use duckly_ports::{Bytes, HttpRequest, HttpTransport, Limits, TransportError};
use duckly_protocol::{ApiError, ErrorCode};
use tokio::sync::Semaphore;

const MIB: u64 = 1024 * 1024;

/// Limits for image fetching.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageConfig {
    /// Largest accepted image, in bytes.
    pub max_bytes: u64,
    /// Time allowed for one image.
    pub timeout: Duration,
    /// Memory the cache may use, in bytes. Older images are dropped first.
    pub cache_bytes: u64,
    /// Images fetched at the same time; the rest wait.
    pub parallel: usize,
}

impl Default for ImageConfig {
    /// 5 MiB per image, 8 s, 64 MiB cache, 6 at a time.
    fn default() -> Self {
        Self {
            max_bytes: 5 * MIB,
            timeout: Duration::from_secs(8),
            cache_bytes: 64 * MIB,
            parallel: 6,
        }
    }
}

/// Least-recently-used cache by URL with a byte budget.
#[derive(Default)]
struct Lru {
    entries: HashMap<String, (Bytes, u64)>,
    used: u64,
    tick: u64,
}

impl Lru {
    fn get(&mut self, key: &str) -> Option<Bytes> {
        self.tick += 1;
        let tick = self.tick;
        self.entries.get_mut(key).map(|(bytes, last)| {
            *last = tick;
            bytes.clone()
        })
    }

    fn put(&mut self, key: String, bytes: Bytes, budget: u64) {
        let size = bytes.len() as u64;
        if size > budget {
            return;
        }
        self.tick += 1;
        if let Some((old, _)) = self.entries.insert(key, (bytes, self.tick)) {
            self.used -= old.len() as u64;
        }
        self.used += size;
        while self.used > budget {
            let oldest = self
                .entries
                .iter()
                .min_by_key(|(_, (_, last))| *last)
                .map(|(key, _)| key.clone());
            let Some(key) = oldest else { break };
            if let Some((gone, _)) = self.entries.remove(&key) {
                self.used -= gone.len() as u64;
            }
        }
    }
}

/// Fetches images for `EngineHandle::fetch_image`.
pub(crate) struct Images {
    transport: Option<Arc<dyn HttpTransport>>,
    cfg: ImageConfig,
    cache: Mutex<Lru>,
    permits: Semaphore,
}

fn error(code: ErrorCode, message: &str, retryable: bool) -> ApiError {
    let mut error = ApiError::new(code, message);
    error.retryable = retryable;
    error
}

/// Messages never contain the URL: it may hold a token.
fn transport_error(e: TransportError) -> ApiError {
    match e {
        TransportError::Blocked(why) => error(
            ErrorCode::InvalidInput,
            &format!("image address blocked: {why:?}"),
            false,
        ),
        TransportError::TooLarge { limit } => error(
            ErrorCode::Unsupported,
            &format!("image larger than {limit} bytes"),
            false,
        ),
        TransportError::Timeout(_) => error(ErrorCode::ProviderFailed, "image timed out", true),
        TransportError::Network(_) => {
            error(ErrorCode::ProviderFailed, "image could not be loaded", true)
        }
    }
}

impl Images {
    pub(crate) fn new(transport: Option<Arc<dyn HttpTransport>>, cfg: ImageConfig) -> Self {
        Self {
            transport,
            cfg,
            cache: Mutex::new(Lru::default()),
            permits: Semaphore::new(cfg.parallel.max(1)),
        }
    }

    pub(crate) async fn fetch(&self, url: &Url) -> Result<Bytes, ApiError> {
        let key = url.as_str().to_string();
        if let Some(hit) = self.lock().get(&key) {
            return Ok(hit);
        }
        let Some(transport) = &self.transport else {
            return Err(error(
                ErrorCode::Unsupported,
                "no transport for images",
                false,
            ));
        };
        let _permit = self
            .permits
            .acquire()
            .await
            .map_err(|_| error(ErrorCode::ProviderFailed, "engine stopped", false))?;
        let limits = Limits {
            max_body: self.cfg.max_bytes,
            total: self.cfg.timeout,
            ..Limits::default()
        };
        let response = transport
            .get(HttpRequest::get(url.clone(), limits))
            .await
            .map_err(transport_error)?;
        if !response.is_success() {
            let message = format!("image request failed with status {}", response.status);
            return Err(error(
                ErrorCode::ProviderFailed,
                &message,
                response.status >= 500,
            ));
        }
        let is_image = response
            .header("content-type")
            .is_some_and(|t| t.trim_start().to_ascii_lowercase().starts_with("image/"));
        if !is_image || response.body.is_empty() {
            return Err(error(ErrorCode::Unsupported, "not an image", false));
        }
        let bytes = response.body;
        self.lock().put(key, bytes.clone(), self.cfg.cache_bytes);
        Ok(bytes)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Lru> {
        // The cache holds no invariants a panic could break; keep using it.
        self.cache.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use async_trait::async_trait;
    use duckly_model::PolicyViolation;
    use duckly_ports::{HttpResponse, Timings};

    use super::*;

    /// Answers by the last path segment: `img*` is a PNG, `page` is HTML, `missing` is 404,
    /// `private` is blocked.
    #[derive(Default)]
    struct FakeTransport {
        calls: AtomicUsize,
    }

    #[async_trait]
    impl HttpTransport for FakeTransport {
        async fn get(&self, req: HttpRequest) -> Result<HttpResponse, TransportError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let name = req.url.path().trim_start_matches('/').to_string();
            let (status, kind) = match name.as_str() {
                "private" => return Err(TransportError::Blocked(PolicyViolation::PrivateAddress)),
                "missing" => (404, "text/plain"),
                "page" => (200, "text/html"),
                _ => (200, "Image/PNG"),
            };
            Ok(HttpResponse {
                status,
                headers: vec![("Content-Type".to_string(), kind.to_string())],
                body: Bytes::from(format!("{name}!")),
                timings: Timings::default(),
            })
        }
    }

    fn url(name: &str) -> Url {
        Url::parse(&format!("https://img.example.invalid/{name}?token=secret")).expect("url")
    }

    fn images(cache_bytes: u64) -> (Images, Arc<FakeTransport>) {
        let transport = Arc::new(FakeTransport::default());
        let cfg = ImageConfig {
            cache_bytes,
            ..ImageConfig::default()
        };
        (Images::new(Some(transport.clone()), cfg), transport)
    }

    #[tokio::test]
    async fn an_image_is_fetched_once_and_then_cached() {
        let (images, transport) = images(1024);
        let first = images.fetch(&url("img1")).await.expect("an image");
        assert_eq!(first, Bytes::from("img1!"));
        let again = images.fetch(&url("img1")).await.expect("from the cache");
        assert_eq!(again, first);
        assert_eq!(transport.calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn failures_are_errors_without_the_url_and_are_not_cached() {
        let (images, transport) = images(1024);
        for (name, code) in [
            ("page", ErrorCode::Unsupported),
            ("missing", ErrorCode::ProviderFailed),
            ("private", ErrorCode::InvalidInput),
        ] {
            let error = images.fetch(&url(name)).await.expect_err(name);
            assert_eq!(error.code, code, "{name}");
            assert!(
                !error.message.contains("secret"),
                "{name}: {}",
                error.message
            );
            assert!(
                !error.message.contains("example"),
                "{name}: {}",
                error.message
            );
        }
        let _ = images.fetch(&url("page")).await;
        assert_eq!(
            transport.calls.load(Ordering::SeqCst),
            4,
            "errors are asked again"
        );
    }

    #[tokio::test]
    async fn the_least_recently_used_image_leaves_first() {
        // Each body is 5 bytes ("imgN!"); the budget holds two.
        let (images, transport) = images(10);
        for name in ["img1", "img2"] {
            images.fetch(&url(name)).await.expect("image");
        }
        images
            .fetch(&url("img1"))
            .await
            .expect("cached, and now the newest");
        images.fetch(&url("img3")).await.expect("pushes out img2");
        assert_eq!(transport.calls.load(Ordering::SeqCst), 3);
        images.fetch(&url("img1")).await.expect("still cached");
        assert_eq!(transport.calls.load(Ordering::SeqCst), 3);
        images.fetch(&url("img2")).await.expect("fetched again");
        assert_eq!(transport.calls.load(Ordering::SeqCst), 4);
    }

    #[tokio::test]
    async fn without_a_transport_images_are_unsupported() {
        let images = Images::new(None, ImageConfig::default());
        let error = images.fetch(&url("img1")).await.expect_err("no transport");
        assert_eq!(error.code, ErrorCode::Unsupported);
    }
}
