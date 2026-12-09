//! Ports: the traits and boundary types through which the core talks to the outside world.

mod downloads;
mod errors;
mod factory;
mod playback;
mod provider;
mod store;
mod transport;

pub use bytes::Bytes;
pub use downloads::{DownloadError, DownloadSource, Downloads, NoDownloads};
pub use errors::{ProviderError, TransportError};
pub use factory::{ProviderFactory, TraceEvent, TraceSink};
pub use playback::{
    ByteSource, GatewayError, GatewayMeta, GatewayPort, NoGateway, Published, ResolveCtx,
    ResolveError, Resolved, Resolver,
};
pub use provider::{Provider, ProviderRequest, ProviderResponse, RequestCtx};
pub use store::{
    Progress, Store, StoreError, StoreOp, StoreSnapshot, StoredProvider, StreamMemory,
};
pub use transport::{
    HostCheck, HttpRequest, HttpResponse, HttpTransport, Limits, Purpose, Timings, Trust,
    UrlVetter, VetContext,
};
