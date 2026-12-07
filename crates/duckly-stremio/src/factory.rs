//! `StremioFactory`: probes manifests and builds `StremioProvider`s.

use std::sync::Arc;

use async_trait::async_trait;
use duckly_model::{FailureKind, Parsed, ProviderDescriptor, ProviderId, Url};
use duckly_ports::{
    HttpRequest, HttpTransport, Limits, Provider, ProviderError, ProviderFactory, StoredProvider,
    Trust,
};

use crate::streams::fnv1a;
use crate::{StremioProvider, base_url, parse_manifest, to_descriptor};

/// Stable id for a transport URL: `stremio:` + 8 hex digits of its FNV-1a hash.
/// The same URL always gives the same id, on every machine and Rust version.
pub fn provider_id(transport_url: &Url) -> ProviderId {
    let hash = fnv1a(&[transport_url.as_str()]);
    ProviderId::new(format!("stremio:{:08x}", hash & 0xffff_ffff))
}

fn invalid(path: &str, detail: impl Into<String>) -> ProviderError {
    ProviderError::new(
        FailureKind::InvalidPayload {
            path: path.to_string(),
        },
        detail,
    )
}

/// Builds Stremio providers over one shared transport.
pub struct StremioFactory {
    http: Arc<dyn HttpTransport>,
}

impl StremioFactory {
    /// A factory using `http` for every request.
    pub fn new(http: Arc<dyn HttpTransport>) -> Self {
        Self { http }
    }
}

#[async_trait]
impl ProviderFactory for StremioFactory {
    async fn probe(
        &self,
        url: &Url,
        local: bool,
    ) -> Result<Parsed<ProviderDescriptor>, ProviderError> {
        let mut request = HttpRequest::get(url.clone(), Limits::manifest());
        if local {
            request.trust = Trust::Local;
        }
        let response = self.http.get(request).await?;
        if !response.is_success() {
            return Err(ProviderError::new(
                FailureKind::HttpStatus(response.status),
                format!("manifest answered with http status {}", response.status),
            ));
        }
        // Error text from serde never contains the URL.
        let manifest = parse_manifest(&response.body).map_err(|e| invalid("$", e.to_string()))?;
        let mut descriptor = to_descriptor(&manifest.value, provider_id(url));
        descriptor.flags.is_local = local;
        Ok(Parsed::with_warnings(descriptor, manifest.warnings))
    }

    fn build(&self, stored: &StoredProvider) -> Result<Arc<dyn Provider>, ProviderError> {
        let base =
            base_url(&stored.transport_url).map_err(|e| invalid("transport_url", e.to_string()))?;
        Ok(Arc::new(StremioProvider::new(
            stored.descriptor.clone(),
            base,
            self.http.clone(),
        )))
    }
}
