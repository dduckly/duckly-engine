//! Domain types of duckly. No I/O, no async.

mod catalog;
mod content;
mod descriptors;
mod details;
mod ids;
mod streams;
mod time;

pub use catalog::{Extras, MediaPreview, Page, PosterShape};
pub use content::{ContentType, MediaRef, VideoRef};
pub use descriptors::{
    Capability, CatalogDescriptor, CatalogRole, ExtraDef, ProviderDescriptor, ProviderFlags,
    ProviderKind, ResourceKind,
};
pub use details::{MediaDetails, VideoEntry};
pub use ids::{ProviderId, QueryId, RequestId, StreamId};
pub use streams::{StreamHints, StreamSource};
pub use time::Timestamp;
