//! Pure core logic of duckly: a reducer over plain state. No tokio, no I/O.

mod msg;
mod scheduler;
mod state;
mod update;

pub use msg::{Effect, Msg, TimerId};
pub use scheduler::{Job, Scheduler};
pub use state::{Config, Inflight, Outcome, ProviderEntry, Query, State, Target};
pub use update::update;
