//! Why a request to a provider did not produce a result.

use serde::{Deserialize, Serialize};

/// Kind of network problem.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum NetErrorKind {
    /// Name resolution failed.
    Dns,
    /// Could not connect.
    Connect,
    /// TLS handshake failed.
    Tls,
    /// Connection was reset.
    Reset,
}

/// Phase of a request in which time ran out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Phase {
    /// Opening the connection.
    Connect,
    /// TLS handshake.
    Tls,
    /// Waiting for the first byte of the response.
    FirstByte,
    /// Reading the body.
    Body,
    /// The overall deadline.
    Overall,
}

/// A security rule that stopped a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PolicyViolation {
    /// The URL scheme is not allowed.
    SchemeNotAllowed,
    /// The address is loopback, private or link-local.
    PrivateAddress,
    /// Too many redirects.
    TooManyRedirects,
    /// A redirect tried to go from https to http.
    SchemeDowngrade,
}

/// Why something cannot be done in this build.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Unsupported {
    /// No resolver can handle this kind of source.
    NeedsResolver {
        /// Short name of the source kind, e.g. `torrent`.
        kind: String,
    },
    /// The source needs a gateway, and none is configured.
    NeedsGateway,
}

/// Why a request failed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum FailureKind {
    /// Network problem.
    Network(NetErrorKind),
    /// Time ran out.
    Timeout {
        /// In which phase.
        phase: Phase,
    },
    /// The server answered with this HTTP status.
    HttpStatus(u16),
    /// The answer could not be understood.
    InvalidPayload {
        /// Where in the payload.
        path: String,
    },
    /// The answer was bigger than allowed.
    TooLarge {
        /// The limit in bytes.
        limit: u64,
    },
    /// A security rule stopped the request.
    Blocked(PolicyViolation),
    /// Not possible in this build.
    Unsupported(Unsupported),
    /// The request was cancelled.
    Cancelled,
    /// We could not build a valid request. Our fault, not the provider's.
    InvalidRequest {
        /// Which part of the request, e.g. `extras.genre`.
        path: String,
    },
}

impl FailureKind {
    /// Whether this failure is the provider's fault, so the circuit breaker counts it.
    /// Blocked, unsupported, cancelled, invalid requests and 4xx are not.
    pub fn counts_against_health(&self) -> bool {
        match self {
            Self::Network(_)
            | Self::Timeout { .. }
            | Self::InvalidPayload { .. }
            | Self::TooLarge { .. } => true,
            Self::HttpStatus(code) => *code >= 500,
            Self::Blocked(_)
            | Self::Unsupported(_)
            | Self::Cancelled
            | Self::InvalidRequest { .. } => false,
        }
    }

    /// True for any timeout.
    pub fn is_timeout(&self) -> bool {
        matches!(self, Self::Timeout { .. })
    }
}
