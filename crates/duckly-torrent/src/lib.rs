//! duckly-torrent: plays `StreamSource::Torrent` streams. A `Resolver` turns a torrent into
//! random-access bytes of one file (`ByteSource`), which the gateway serves to the player
//! with seeking. The BitTorrent client sits behind `TorrentBackend`. Engine decision 034
//! and the project doc `duckly-torrent.md`.

mod backend;
mod kept;
mod known;
mod librqbit_backend;
mod lifecycle;
mod resolver;
mod select;
mod spec;

#[cfg(test)]
mod tests;

pub use backend::{BackendError, Opened, StreamOptions, TorrentBackend};
pub use librqbit_backend::{LibrqbitBackend, LibrqbitConfig};
pub use lifecycle::{CacheAction, CachePolicy, MIN_UPLOAD_LIMIT, TorrentUse, UploadLimits, plan};
pub use resolver::{TorrentConfig, TorrentResolver};
pub use select::{TorrentFile, choose_file};
pub use spec::{MAX_TRACKERS, SpecError, TorrentSpec};
