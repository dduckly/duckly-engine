//! What goes into the reducer (`Msg`) and what comes out (`Effect`).

use std::time::Duration;

use duckly_model::{Parsed, ProviderId, RequestId};
use duckly_ports::{ProviderError, ProviderRequest, ProviderResponse};
use duckly_protocol::Command;

/// Something that happened: a client command or a finished request.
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
}
