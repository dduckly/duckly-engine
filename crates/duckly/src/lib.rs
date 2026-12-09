//! duckly: one crate to depend on. Re-exports the public API and starts an engine with
//! the default adapters (reqwest transport, SQLite or in-memory store, Stremio addons).

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

pub use duckly_core::Config;
pub use duckly_engine::{
    BuildError, CacheConfig, DownloadsFeed, Engine, EngineBuilder, EngineClosed, EngineHandle,
    ImageConfig, Playback, Subscription, human_bytes,
};
pub use duckly_gateway::GatewayConfig;
pub use duckly_model as model;
pub use duckly_ports::Bytes;
pub use duckly_protocol as protocol;
#[cfg(feature = "torrent")]
pub use duckly_torrent::{CachePolicy, TorrentConfig, UploadLimits};

use duckly_gateway::LoopbackGateway;
use duckly_net::{DirectUrlResolver, NetConfig, ReqwestTransport};
use duckly_ports::{HttpTransport, Store};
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
    /// Loopback gateway limits (serves byte sources to external players).
    pub gateway: GatewayConfig,
    /// Torrent streaming.
    #[cfg(feature = "torrent")]
    pub torrent: TorrentOptions,
}

/// Torrent streaming settings.
#[cfg(feature = "torrent")]
#[derive(Debug, Clone)]
pub struct TorrentOptions {
    /// Play torrent streams at all. On by default.
    pub enabled: bool,
    /// Where torrent data goes. Default: `<data_dir>/torrents`, or a temporary folder
    /// when the engine keeps everything in memory.
    pub download_dir: Option<PathBuf>,
    /// Resolver settings (metadata timeout).
    pub resolver: TorrentConfig,
    /// Grace period and cache cap for torrents that are not kept.
    pub cache: CachePolicy,
    /// Upload speed while watching and while kept files only seed. No limit by default.
    pub upload: UploadLimits,
}

#[cfg(feature = "torrent")]
impl Default for TorrentOptions {
    fn default() -> Self {
        Self {
            enabled: true,
            download_dir: None,
            resolver: TorrentConfig::default(),
            cache: CachePolicy::default(),
            upload: UploadLimits::default(),
        }
    }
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
    let store: Arc<dyn Store> = match options.data_dir.clone() {
        Some(dir) => {
            std::fs::create_dir_all(&dir).map_err(StartError::DataDir)?;
            Arc::new(SqliteStore::open(dir.join("data.db")).map_err(StartError::Store)?)
        }
        None => Arc::new(MemoryStore::new()),
    };
    let builder = Engine::builder()
        .store(store)
        .factory(Arc::new(StremioFactory::new(transport.clone())))
        .transport(transport)
        .resolver(Arc::new(DirectUrlResolver))
        .gateway(Arc::new(LoopbackGateway::new(options.gateway)))
        .config(options.config);
    #[cfg(feature = "torrent")]
    let builder = with_torrents(builder, &options.torrent, options.data_dir.as_deref());
    builder.build().await.map_err(StartError::Engine)
}

/// Registers the torrent resolver. librqbit itself starts on the first torrent.
#[cfg(feature = "torrent")]
fn with_torrents(
    builder: EngineBuilder,
    torrent: &TorrentOptions,
    data_dir: Option<&std::path::Path>,
) -> EngineBuilder {
    if !torrent.enabled {
        return builder;
    }
    let download_dir = torrent
        .download_dir
        .clone()
        .unwrap_or_else(|| match data_dir {
            Some(dir) => dir.join("torrents"),
            None => std::env::temp_dir().join("duckly-torrents"),
        });
    let mut config = duckly_torrent::LibrqbitConfig::new(download_dir);
    config.policy = torrent.cache;
    config.upload = torrent.upload;
    let backend = Arc::new(duckly_torrent::LibrqbitBackend::new(config));
    // Kept torrents resume seeding right away; without them librqbit waits for the first
    // torrent. A failure here only delays them until the first playback.
    let resuming = backend.clone();
    tokio::spawn(async move {
        let _ = resuming.resume().await;
    });
    let resolver = duckly_torrent::TorrentResolver::new(
        backend.clone(),
        Arc::new(duckly_net::DefaultUrlVetter),
        Arc::new(duckly_net::DnsHostCheck::default()),
        torrent.resolver,
    );
    builder.resolver(Arc::new(resolver)).downloads(backend)
}
