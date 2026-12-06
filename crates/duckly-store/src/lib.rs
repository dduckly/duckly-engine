//! Store adapters: in-memory and SQLite. Both pass the same contract tests.

mod memory;
mod sqlite;

#[cfg(test)]
mod contract;

pub use memory::MemoryStore;
pub use sqlite::SqliteStore;

use duckly_ports::StoreError;

/// How many played streams are remembered.
pub const MEMORY_LIMIT: usize = 200;

pub(crate) fn store_error(error: impl std::fmt::Display) -> StoreError {
    StoreError(error.to_string())
}
