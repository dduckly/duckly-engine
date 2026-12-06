//! Ports: the traits and boundary types through which the core talks to the outside world.

mod errors;
mod playback;
mod provider;
mod store;
mod transport;

pub use errors::{ProviderError, TransportError};
pub use playback::{
    ByteSource, GatewayError, GatewayMeta, GatewayPort, NoGateway, ResolveCtx, ResolveError,
    Resolved, Resolver,
};
pub use provider::{Provider, ProviderRequest, ProviderResponse, RequestCtx};
pub use store::{
    Progress, Store, StoreError, StoreOp, StoreSnapshot, StoredProvider, StreamMemory,
};
pub use transport::{
    HttpRequest, HttpResponse, HttpTransport, Limits, Purpose, Timings, Trust, UrlVetter,
    VetContext,
};
