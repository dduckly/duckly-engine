//! What goes into the reducer (`Msg`) and what comes out (`Effect`).

use std::time::{Duration, Instant};

use duckly_model::{Parsed, ProviderId, QueryId, RequestId};
use duckly_ports::{ProviderError, ProviderRequest, ProviderResponse};
use duckly_protocol::Command;

/// Names a timer, so the runtime can fire or cancel it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TimerId {
    /// A query stops waiting for slow providers.
    Deadline(QueryId),
}

/// Something that happened: a client command, a finished request or a timer.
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
        /// Give up after this long.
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
}
