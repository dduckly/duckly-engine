//! Domain types of duckly. No I/O, no async.

mod catalog;
mod content;
mod descriptors;
mod details;
mod downloads;
mod failure;
mod ids;
mod library;
mod parsed;
mod preferences;
mod redact;
mod routing;
mod streams;
mod subtitles;
mod time;

pub use catalog::{Extras, MediaPreview, Page, PosterShape};
pub use content::{ContentType, MediaRef, VideoRef};
pub use descriptors::{
    Capability, CatalogDescriptor, CatalogRole, ExtraDef, ProviderDescriptor, ProviderFlags,
    ProviderKind, ResourceKind,
};
pub use details::{MediaDetails, Trailer, VideoEntry};
pub use downloads::{DownloadActivity, DownloadInfo};
pub use failure::{FailureKind, NetErrorKind, Phase, PolicyViolation, Unsupported};
pub use ids::{ProviderId, QueryId, RequestId, StreamId};
pub use library::LibraryItem;
pub use parsed::{Parsed, Warning};
pub use preferences::{MAX_LANGS, Preferences};
pub use redact::Redacted;
pub use routing::{Eligibility, NotEligibleReason, eligible};
pub use streams::{
    AudioChannels, AudioFormat, Codec, Hdr, Resolution, SourceKind, StreamAttrs, StreamCandidate,
    StreamHints, StreamSource,
};
pub use subtitles::{LangTag, SubOrigin, SubtitleCandidate, SubtitleHints};
pub use time::Timestamp;

/// Re-exported so crates above the model use the same `Url` type without their own dependency.
pub use url::Url;
