//! duckly: one crate to depend on. Re-exports the public API and starts an engine with
//! the default adapters (reqwest transport, SQLite or in-memory store, Stremio addons).

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

pub use duckly_core::Config;
pub use duckly_engine::{
    BuildError, CacheConfig, Engine, EngineBuilder, EngineClosed, EngineHandle, ImageConfig,
    Playback, Subscription,
};
pub use duckly_model as model;
pub use duckly_ports::Bytes;
pub use duckly_protocol as protocol;

use duckly_net::{DirectUrlResolver, NetConfig, ReqwestTransport};
use duckly_ports::{HttpTransport, NoGateway, Store};
use duckly_store::{MemoryStore, SqliteStore};
use duckly_stremio::StremioFactory;

/// Where to keep data, and how to tune the engine.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// Folder for `data.db`. `None` keeps everything in memory.
    pub data_dir: Option<PathBuf>,
    /// Core settings.
    pub config: Config,
    /// Network settings.
    pub net: NetConfig,
}

/// The engine could not start.
#[derive(Debug)]
pub enum StartError {
    /// The data folder could not be created.
    DataDir(std::io::Error),
    /// The HTTP client could not be built.
    Net(duckly_net::NetSetupError),
    /// The database could not be opened.
    Store(duckly_ports::StoreError),
    /// The engine itself failed to start.
    Engine(BuildError),
}

impl fmt::Display for StartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DataDir(e) => write!(f, "could not create the data folder: {e}"),
            Self::Net(e) => e.fmt(f),
            Self::Store(e) => e.fmt(f),
            Self::Engine(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for StartError {}

/// Starts an engine with the default adapters. Must be called inside a tokio runtime.
pub async fn start(options: Options) -> Result<Engine, StartError> {
    let transport: Arc<dyn HttpTransport> =
        Arc::new(ReqwestTransport::new(options.net).map_err(StartError::Net)?);
    let store: Arc<dyn Store> = match options.data_dir {
        Some(dir) => {
            std::fs::create_dir_all(&dir).map_err(StartError::DataDir)?;
            Arc::new(SqliteStore::open(dir.join("data.db")).map_err(StartError::Store)?)
        }
        None => Arc::new(MemoryStore::new()),
    };
    Engine::builder()
        .store(store)
        .factory(Arc::new(StremioFactory::new(transport.clone())))
        .transport(transport)
        .resolver(Arc::new(DirectUrlResolver))
        .gateway(Arc::new(NoGateway))
        .config(options.config)
        .build()
        .await
        .map_err(StartError::Engine)
}
