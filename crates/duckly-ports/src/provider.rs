//! The provider port: anything that can answer catalog, meta, stream and subtitle requests.

use async_trait::async_trait;
use duckly_model::{
    ContentType, Extras, MediaDetails, MediaPreview, MediaRef, Page, Parsed, ProviderDescriptor,
    RequestId, StreamCandidate, SubtitleCandidate, SubtitleHints, VideoRef,
};

use crate::ProviderError;

/// A question for a provider.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ProviderRequest {
    /// A page of a catalog, optionally filtered or searched.
    Catalog {
        /// Type of the catalog.
        content_type: ContentType,
        /// Id of the catalog.
        catalog_id: String,
        /// Search, genre, skip and other extras.
        extras: Extras,
    },
    /// Details of one item.
    Meta(MediaRef),
    /// Playable sources for one video.
    Streams(VideoRef),
    /// Subtitles for one video.
    Subtitles {
        /// The video.
        video: VideoRef,
        /// Facts that help matching.
        hints: SubtitleHints,
    },
}

/// A provider's answer, matching the request kind.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum ProviderResponse {
    /// Answer to `Catalog`.
    Catalog(Page<MediaPreview>),
    /// Answer to `Meta`. Boxed: details are much bigger than the other variants.
    Meta(Box<MediaDetails>),
    /// Answer to `Streams`.
    Streams(Vec<StreamCandidate>),
    /// Answer to `Subtitles`.
    Subtitles(Vec<SubtitleCandidate>),
}

/// Context passed along with every request.
#[derive(Debug, Clone, Copy)]
pub struct RequestCtx {
    /// Id of this request, for diagnostics.
    pub request_id: RequestId,
}

/// A source of media information.
#[async_trait]
pub trait Provider: Send + Sync {
    /// What this provider can do.
    fn descriptor(&self) -> &ProviderDescriptor;

    /// Answers one request.
    ///
    /// Must be cancel-safe: the runtime cancels a request by dropping the
    /// returned future at any `.await` point, so no half-done state may be left behind.
    async fn fetch(
        &self,
        req: ProviderRequest,
        ctx: &RequestCtx,
    ) -> Result<Parsed<ProviderResponse>, ProviderError>;
}
