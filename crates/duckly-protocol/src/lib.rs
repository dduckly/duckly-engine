//! The public API surface: commands in, events and views out.
//!
//! Every type here is `Serialize + Deserialize`: no closures and no `Arc<dyn …>`,
//! so a remote client (server mode, later) can use the same protocol.

mod commands;
mod events;
mod views;

pub use commands::{Command, PlayerReport, QueryKind};
pub use events::{ApiError, ErrorCode, Event, InstallPreview, Level, PlayHandle, PlayTarget};
pub use views::{
    AddonOutcome, AddonView, AddonsView, ContinueItem, ContinueView, HealthState, HealthView,
    HomeView, LibraryView, Loadable, MetaView, OverlapWarning, RankedStream, ScoreReason,
    SearchHit, SearchView, ShelfView, SkipReason, StreamsView, SubtitlesView, TargetOutcome, View,
};

/// Version of this API. Bumped on breaking changes.
pub const API_VERSION: u32 = 1;
