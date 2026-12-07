//! Playback ports: turning a stream source into something a player can open.

use std::fmt;
use std::sync::Arc;

use async_trait::async_trait;
use bytes::Bytes;
use duckly_model::{StreamSource, Url};

/// Context for one resolve call.
#[derive(Debug, Clone, Default)]
pub struct ResolveCtx {
    /// Request headers the provider asked for, already filtered by the allowlist.
    pub headers: Vec<(String, String)>,
}

/// What a resolver produced.
#[derive(Clone)]
pub enum Resolved {
    /// The player can open this URL directly.
    Direct {
        /// The URL.
        url: Url,
        /// Headers to send.
        headers: Vec<(String, String)>,
    },
    /// Only bytes are available; a gateway must serve them to the player.
    Bytes(Arc<dyn ByteSource>),
}

impl fmt::Debug for Resolved {
    /// Never prints the URL: it may carry a token.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Direct { url, headers } => f
                .debug_struct("Direct")
                .field("host", &url.host_str().unwrap_or("?"))
                .field("headers", &headers.len())
                .finish(),
            Self::Bytes(source) => f.debug_tuple("Bytes").field(&source.len()).finish(),
        }
    }
}

/// A resolver failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ResolveError {
    /// No resolver handles this source.
    #[error("no resolver for {0}")]
    NoResolver(String),
    /// The resolver tried and failed.
    #[error("resolve failed: {0}")]
    Failed(String),
}

/// Turns a source into a playable target.
#[async_trait]
pub trait Resolver: Send + Sync {
    /// Whether this resolver handles the source at all.
    fn can_resolve(&self, src: &StreamSource) -> bool;
    /// Resolves it. Must be cancel-safe.
    async fn resolve(&self, src: &StreamSource, ctx: &ResolveCtx)
    -> Result<Resolved, ResolveError>;
}

/// Random-access bytes of a video (for a future torrent or archive resolver).
#[async_trait]
pub trait ByteSource: Send + Sync {
    /// Total length, when known.
    fn len(&self) -> Option<u64>;
    /// True when the length is known to be zero.
    fn is_empty(&self) -> bool {
        self.len() == Some(0)
    }
    /// Reads `len` bytes at `offset`. Must be cancel-safe.
    async fn read_at(&self, offset: u64, len: usize) -> std::io::Result<Bytes>;
}

/// Facts about a published byte source.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GatewayMeta {
    /// File name, used for the content type.
    pub filename: Option<String>,
}

/// The gateway could not publish.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GatewayError {
    /// No gateway in this build.
    #[error("no gateway is configured")]
    Unavailable,
}

/// Serves a byte source over loopback HTTP so any player can open it.
#[async_trait]
pub trait GatewayPort: Send + Sync {
    /// Publishes the source and returns its loopback URL.
    async fn publish(
        &self,
        src: Arc<dyn ByteSource>,
        meta: GatewayMeta,
    ) -> Result<Url, GatewayError>;
}

/// Null object: the slot for a future gateway. Always `Unavailable`.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoGateway;

#[async_trait]
impl GatewayPort for NoGateway {
    async fn publish(
        &self,
        _src: Arc<dyn ByteSource>,
        _meta: GatewayMeta,
    ) -> Result<Url, GatewayError> {
        Err(GatewayError::Unavailable)
    }
}
