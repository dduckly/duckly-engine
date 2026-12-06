//! Errors that cross the port boundary.

use duckly_model::{FailureKind, NetErrorKind, Phase, PolicyViolation};

/// Why an HTTP transport could not deliver a response.
/// Never carries a URL, so it is safe to print.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TransportError {
    /// Network problem.
    #[error("network error: {0:?}")]
    Network(NetErrorKind),
    /// Time ran out.
    #[error("timeout in phase {0:?}")]
    Timeout(Phase),
    /// The response was bigger than the limit.
    #[error("response larger than {limit} bytes")]
    TooLarge {
        /// The limit in bytes.
        limit: u64,
    },
    /// A security rule stopped the request.
    #[error("blocked by policy: {0:?}")]
    Blocked(PolicyViolation),
}

/// A provider could not answer a request.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{detail}")]
pub struct ProviderError {
    /// Machine-readable reason.
    pub kind: FailureKind,
    /// Human-readable text. Must already be redacted: never put a URL here.
    pub detail: String,
}

impl ProviderError {
    /// Creates a provider error.
    pub fn new(kind: FailureKind, detail: impl Into<String>) -> Self {
        Self {
            kind,
            detail: detail.into(),
        }
    }
}

impl From<TransportError> for ProviderError {
    fn from(error: TransportError) -> Self {
        let detail = error.to_string();
        let kind = match error {
            TransportError::Network(kind) => FailureKind::Network(kind),
            TransportError::Timeout(phase) => FailureKind::Timeout { phase },
            TransportError::TooLarge { limit } => FailureKind::TooLarge { limit },
            TransportError::Blocked(violation) => FailureKind::Blocked(violation),
        };
        Self { kind, detail }
    }
}
