//! What goes into the reducer (`Msg`) and what comes out (`Effect`).

use std::time::{Duration, Instant};

use duckly_model::{Parsed, ProviderDescriptor, ProviderId, QueryId, RequestId, StreamSource, Url};
use duckly_ports::{
    ProviderError, ProviderRequest, ProviderResponse, ResolveError, Resolved, StoreOp,
    StoreSnapshot, StoredProvider,
};
use duckly_protocol::{Command, Event};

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
    /// Saved data, loaded once at startup.
    Loaded(StoreSnapshot),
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
    },
    /// Write to the store.
    Persist(StoreOp),
    /// Tell clients something.
    Emit(Event),
    /// Build a live provider for this stored one.
    RegisterProvider(StoredProvider),
    /// Drop the live provider.
    UnregisterProvider(ProviderId),
}
