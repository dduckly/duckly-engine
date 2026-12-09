//! The runtime around the pure core: a tokio actor that feeds `duckly_core::update`,
//! runs its effects through the ports, and publishes views to subscribers.

mod actor;
mod builder;
mod decorators;
mod downloads_feed;
mod handle;
mod images;
mod trace;

#[cfg(test)]
mod tests;

pub use builder::{BuildError, Engine, EngineBuilder};
pub use decorators::{CacheConfig, Cached, Retry, Traced, resource_name};
pub use downloads_feed::{DownloadsFeed, FEED_EVERY};
pub use handle::{EngineClosed, EngineHandle, Playback, Subscription};
pub use images::ImageConfig;
pub use trace::{RingTrace, explain, explain_downloads, human_bytes};
