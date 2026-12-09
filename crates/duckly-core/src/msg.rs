//! What goes into the reducer (`Msg`) and what comes out (`Effect`).

use std::time::{Duration, Instant};

use duckly_model::{
    Parsed, ProviderDescriptor, ProviderId, QueryId, RequestId, StreamSource, Url, VideoRef,
};
use std::fmt;
use std::sync::Arc;

use duckly_ports::{
    ByteSource, DownloadSource, GatewayError, GatewayMeta, ProviderError, ProviderRequest,
    ProviderResponse, Published, ResolveError, Resolved, StoreOp, StoreSnapshot, StoredProvider,
};
use duckly_protocol::{ApiError, Command, Event};

/// Names a timer, so the runtime can fire or cancel it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TimerId {
    /// A query stops waiting for slow providers.
    Deadline(QueryId),
    /// A meta query asks the next provider (the number is the attempt).
    Hedge(QueryId, u32),
    /// Time to fetch all manifests again.
    Refresh,
}

/// Something that happened.
#[derive(Debug, Clone)]
pub enum Msg {
    /// A command from a client.
    Cmd(Command),
    /// A provider answered (or failed).
    Response {
        /// Which request this answers.
        req: RequestId,
        /// How long it took.
        elapsed: Duration,
        /// The answer.
        result: Result<Parsed<ProviderResponse>, ProviderError>,
    },
    /// A timer set with `Effect::SetTimer` fired.
    Timer(TimerId),
    /// Answer to `Effect::Probe`: the manifest, already turned into a descriptor.
    Probed {
        /// Which probe.
        req: RequestId,
        /// The descriptor (with parse warnings) or why it failed.
        result: Result<Parsed<ProviderDescriptor>, ProviderError>,
    },
    /// Answer to `Effect::Resolve`.
    Resolved {
        /// Which resolve.
        req: RequestId,
        /// What the resolver produced.
        result: Result<Resolved, ResolveError>,
    },
    /// Answer to `Effect::OpenDownload`.
    DownloadOpened {
        /// Which lookup.
        req: RequestId,
        /// The file to stream, or why it cannot be played.
        result: Result<DownloadSource, ApiError>,
    },
    /// Answer to `Effect::Publish`: the gateway URL, or why there is none.
    Published {
        /// Which playback.
        req: RequestId,
        /// Loopback URL and session, or why there is none.
        result: Result<Published, GatewayError>,
    },
    /// Saved data, loaded once at startup.
    Loaded(StoreSnapshot),
}

/// A byte source handed to the gateway. Compared by identity, printed by length.
#[derive(Clone)]
pub struct SharedSource(pub Arc<dyn ByteSource>);

impl PartialEq for SharedSource {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::addr_eq(Arc::as_ptr(&self.0), Arc::as_ptr(&other.0))
    }
}

impl fmt::Debug for SharedSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("SharedSource").field(&self.0.len()).finish()
    }
}

/// Something the runtime must do. The reducer only describes it.
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    /// Ask a provider.
    Fetch {
        /// Id to put on the response.
        req: RequestId,
        /// Whom to ask.
        provider: ProviderId,
        /// What to ask.
        request: ProviderRequest,
        /// Give up after this long (counted from now, not from when it was queued).
        timeout: Duration,
    },
    /// Stop a request that is still running.
    Cancel {
        /// Which request.
        req: RequestId,
    },
    /// Send `Msg::Timer(id)` at `at`.
    SetTimer {
        /// Which timer.
        id: TimerId,
        /// When to fire.
        at: Instant,
    },
    /// Forget a timer that has not fired yet.
    CancelTimer(TimerId),
    /// Fetch and parse a manifest; answer with `Msg::Probed`.
    Probe {
        /// Id to put on the answer.
        req: RequestId,
        /// Manifest URL (a secret).
        url: Url,
        /// The addon runs on the user's machine or LAN.
        local: bool,
    },
    /// Turn a stream source into a playable target; answer with `Msg::Resolved`.
    Resolve {
        /// Id to put on the answer.
        req: RequestId,
        /// The source.
        source: StreamSource,
        /// Headers allowed by the header allowlist.
        headers: Vec<(String, String)>,
        /// Keep the downloaded file after watching.
        keep: bool,
        /// What is being played, for a downloads list.
        title: Option<String>,
        /// The video being played, so a download can be played again as it.
        video: Option<VideoRef>,
    },
    /// Look up how to play a download again; answer with `Msg::DownloadOpened`
    /// (decision 049).
    OpenDownload {
        /// Id to put on the answer.
        req: RequestId,
        /// The download (its info hash).
        id: String,
    },
    /// Publish bytes through the gateway so a player can open them.
    Publish {
        /// Id to put on the answer.
        req: RequestId,
        /// The bytes.
        source: SharedSource,
        /// File name and such, for the content type.
        meta: GatewayMeta,
    },
    /// Stop serving a gateway session.
    Unpublish(String),
    /// Write to the store.
    Persist(StoreOp),
    /// Tell clients something.
    Emit(Event),
    /// Build a live provider for this stored one.
    RegisterProvider(StoredProvider),
    /// Drop the live provider.
    UnregisterProvider(ProviderId),
}
