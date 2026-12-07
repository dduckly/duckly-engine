//! Building live providers, and diagnostics events.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use duckly_model::{Parsed, ProviderDescriptor, ProviderId, RequestId, Url};

use crate::{Provider, ProviderError, StoredProvider};

/// Turns manifest URLs into descriptors and stored providers into live ones.
/// One implementation per kind of source (Stremio today).
#[async_trait]
pub trait ProviderFactory: Send + Sync {
    /// Fetches and parses the manifest at `url` (install step 2). `local` allows http and
    /// private addresses, for addons the user marked as running on their machine or LAN.
    async fn probe(
        &self,
        url: &Url,
        local: bool,
    ) -> Result<Parsed<ProviderDescriptor>, ProviderError>;
    /// Builds the live provider for a stored one.
    fn build(&self, stored: &StoredProvider) -> Result<Arc<dyn Provider>, ProviderError>;
}

/// One finished provider call, already redacted (no URLs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceEvent {
    /// Who answered.
    pub provider: ProviderId,
    /// Which request.
    pub request: RequestId,
    /// `catalog`, `meta`, `stream` or `subtitles`.
    pub resource: &'static str,
    /// Short result, e.g. `ok 12`, `empty`, `failed HttpStatus(503)`, `cache hit`.
    pub outcome: String,
    /// How long it took.
    pub elapsed: Duration,
}

/// Receives trace events. Must be cheap and must not block.
pub trait TraceSink: Send + Sync {
    /// Records one event.
    fn record(&self, event: TraceEvent);
}
