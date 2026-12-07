//! Pure core logic of duckly: a reducer over plain state. No tokio, no I/O.
//!
//! The engine feeds `Msg`s into [`update`], runs the returned [`Effect`]s through the ports,
//! and rebuilds [`view`]s for the queries in `State::touched`.

mod config;
mod fanout;
mod flows;
mod health;
mod msg;
pub mod rank;
mod scheduler;
mod state;
mod update;
mod views;

#[cfg(test)]
mod tests;

pub use config::{BreakerConfig, Config};
pub use health::{Breaker, BreakerState, CallResult, Health};
pub use msg::{Effect, Msg, SharedSource, TimerId};
pub use scheduler::{Job, Scheduler};
pub use state::{
    Inflight, PendingInstall, PendingPlay, Playing, ProbePurpose, ProviderEntry, Query, QueryData,
    Shelf, State, Target,
};
pub use update::update;
pub use views::{Rankers, view, view_with};
