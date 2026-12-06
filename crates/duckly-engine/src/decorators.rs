//! Decorators around `Provider` (Chain of Responsibility): each adds one concern and
//! forwards to the inner provider. The engine stacks them as `Traced(Cached(Retry(p)))`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use duckly_model::{FailureKind, Parsed, ProviderDescriptor, RequestId, Warning};
use duckly_ports::{
    Provider, ProviderError, ProviderRequest, ProviderResponse, RequestCtx, TraceEvent, TraceSink,
};
use tokio::time::Instant;

type Answer = Result<Parsed<ProviderResponse>, ProviderError>;

/// Short name of the resource a request is for.
pub fn resource_name(request: &ProviderRequest) -> &'static str {
    match request {
        ProviderRequest::Catalog { .. } => "catalog",
        ProviderRequest::Meta(_) => "meta",
        ProviderRequest::Streams(_) => "stream",
        ProviderRequest::Subtitles { .. } => "subtitles",
        _ => "other",
    }
}

// ---- Retry --------------------------------------------------------------------------

/// Retries once after a short pause, only for network errors and 5xx (all requests are
/// idempotent GETs).
pub struct Retry {
    inner: Arc<dyn Provider>,
}

impl Retry {
    /// Wraps `inner`.
    pub fn new(inner: Arc<dyn Provider>) -> Self {
        Self { inner }
    }
}

fn retryable(kind: &FailureKind) -> bool {
    matches!(kind, FailureKind::Network(_))
        || matches!(kind, FailureKind::HttpStatus(c) if *c >= 500)
}

/// 200 to 600 ms, spread by request id (deterministic, no random generator needed).
fn jitter(req: RequestId) -> Duration {
    Duration::from_millis(200 + req.0.wrapping_mul(7919) % 401)
}

#[async_trait]
impl Provider for Retry {
    fn descriptor(&self) -> &ProviderDescriptor {
        self.inner.descriptor()
    }

    async fn fetch(&self, req: ProviderRequest, ctx: &RequestCtx) -> Answer {
        match self.inner.fetch(req.clone(), ctx).await {
            Err(error) if retryable(&error.kind) => {
                tokio::time::sleep(jitter(ctx.request_id)).await;
                self.inner.fetch(req, ctx).await
            }
            other => other,
        }
    }
}

// ---- Cached -------------------------------------------------------------------------

/// How long answers stay fresh, and how long a stale one may stand in for a failure.
#[derive(Debug, Clone)]
pub struct CacheConfig {
    /// Catalog pages.
    pub catalog_ttl: Duration,
    /// Details.
    pub meta_ttl: Duration,
    /// Stream lists (they change and links expire).
    pub stream_ttl: Duration,
    /// Subtitle lists.
    pub subtitles_ttl: Duration,
    /// After expiry, an entry may still answer when the provider fails (stale-if-error).
    pub stale_for: Duration,
    /// Entries per provider; the oldest is dropped first.
    pub max_entries: usize,
}

impl Default for CacheConfig {
    fn default() -> Self {
        Self {
            catalog_ttl: Duration::from_secs(600),
            meta_ttl: Duration::from_secs(600),
            stream_ttl: Duration::from_secs(120),
            subtitles_ttl: Duration::from_secs(600),
            stale_for: Duration::from_secs(3600),
            max_entries: 500,
        }
    }
}

struct Entry {
    value: Parsed<ProviderResponse>,
    stored: Instant,
}

/// In-memory answer cache with stale-if-error.
pub struct Cached {
    inner: Arc<dyn Provider>,
    cfg: CacheConfig,
    entries: Mutex<HashMap<String, Entry>>,
}

impl Cached {
    /// Wraps `inner`.
    pub fn new(inner: Arc<dyn Provider>, cfg: CacheConfig) -> Self {
        Self {
            inner,
            cfg,
            entries: Mutex::new(HashMap::new()),
        }
    }

    fn ttl(&self, req: &ProviderRequest) -> Duration {
        match req {
            ProviderRequest::Meta(_) => self.cfg.meta_ttl,
            ProviderRequest::Streams(_) => self.cfg.stream_ttl,
            ProviderRequest::Subtitles { .. } => self.cfg.subtitles_ttl,
            _ => self.cfg.catalog_ttl,
        }
    }

    /// The cached answer if younger than `max_age`.
    fn lookup(&self, key: &str, max_age: Duration) -> Option<Parsed<ProviderResponse>> {
        let entries = self.entries.lock().ok()?;
        let entry = entries.get(key)?;
        (entry.stored.elapsed() <= max_age).then(|| entry.value.clone())
    }

    fn store(&self, key: String, value: Parsed<ProviderResponse>) {
        let Ok(mut entries) = self.entries.lock() else {
            return;
        };
        if entries.len() >= self.cfg.max_entries {
            let oldest = entries
                .iter()
                .min_by_key(|(_, e)| e.stored)
                .map(|(k, _)| k.clone());
            if let Some(oldest) = oldest {
                entries.remove(&oldest);
            }
        }
        entries.insert(
            key,
            Entry {
                value,
                stored: Instant::now(),
            },
        );
    }
}

#[async_trait]
impl Provider for Cached {
    fn descriptor(&self) -> &ProviderDescriptor {
        self.inner.descriptor()
    }

    async fn fetch(&self, req: ProviderRequest, ctx: &RequestCtx) -> Answer {
        // The request's Debug form is a complete, stable key (extras are sorted).
        let key = format!("{req:?}");
        let ttl = self.ttl(&req);
        if let Some(hit) = self.lookup(&key, ttl) {
            return Ok(hit);
        }
        match self.inner.fetch(req, ctx).await {
            Ok(value) => {
                self.store(key, value.clone());
                Ok(value)
            }
            Err(error) if error.kind.counts_against_health() => {
                match self.lookup(&key, ttl.saturating_add(self.cfg.stale_for)) {
                    Some(mut stale) => {
                        stale.warnings.push(Warning::new(
                            "$cache",
                            format!("stale answer: the provider failed ({:?})", error.kind),
                        ));
                        Ok(stale)
                    }
                    None => Err(error),
                }
            }
            Err(error) => Err(error),
        }
    }
}

// ---- Traced -------------------------------------------------------------------------

/// Records every finished call (redacted: no URLs) into a `TraceSink`.
pub struct Traced {
    inner: Arc<dyn Provider>,
    sink: Arc<dyn TraceSink>,
}

impl Traced {
    /// Wraps `inner`.
    pub fn new(inner: Arc<dyn Provider>, sink: Arc<dyn TraceSink>) -> Self {
        Self { inner, sink }
    }
}

fn summary(answer: &Answer) -> String {
    match answer {
        Ok(parsed) => {
            let count = match &parsed.value {
                ProviderResponse::Catalog(page) => Some(page.items.len()),
                ProviderResponse::Streams(list) => Some(list.len()),
                ProviderResponse::Subtitles(list) => Some(list.len()),
                _ => None,
            };
            let mut text = match count {
                Some(0) => "empty".to_string(),
                Some(n) => format!("ok {n}"),
                None => "ok".to_string(),
            };
            if !parsed.warnings.is_empty() {
                text.push_str(&format!(" ({} warnings)", parsed.warnings.len()));
            }
            text
        }
        Err(error) => format!("failed {:?}", error.kind),
    }
}

#[async_trait]
impl Provider for Traced {
    fn descriptor(&self) -> &ProviderDescriptor {
        self.inner.descriptor()
    }

    async fn fetch(&self, req: ProviderRequest, ctx: &RequestCtx) -> Answer {
        let resource = resource_name(&req);
        let started = Instant::now();
        let answer = self.inner.fetch(req, ctx).await;
        self.sink.record(TraceEvent {
            provider: self.inner.descriptor().id.clone(),
            request: ctx.request_id,
            resource,
            outcome: summary(&answer),
            elapsed: started.elapsed(),
        });
        answer
    }
}
