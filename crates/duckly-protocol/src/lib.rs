//! The public API surface: commands in, events and views out. Everything here is serializable.
//!
//! Minimal for now: only what the reducer skeleton needs. Grows in Layer 3.

use duckly_model::QueryId;
use serde::{Deserialize, Serialize};

/// Version of this API. Bumped on breaking changes.
pub const API_VERSION: u32 = 1;

/// What a live query asks for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum QueryKind {
    /// Free-text search across all enabled providers.
    Search {
        /// What the user typed.
        text: String,
    },
}

/// Something a client asks the engine to do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Command {
    /// Start a live query. Reusing an id replaces the old query.
    Subscribe {
        /// Chosen by the caller (the engine hands them out).
        id: QueryId,
        /// What to look for.
        kind: QueryKind,
    },
    /// Stop a live query and cancel everything it still waits for.
    Unsubscribe(QueryId),
}
