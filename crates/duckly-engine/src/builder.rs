//! `EngineBuilder`: the composition root. Every port is injected here, once.

use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};

use duckly_core::{Config, Msg, Rankers, State};
use duckly_ports::{
    Downloads, GatewayPort, HttpTransport, NoDownloads, NoGateway, ProviderFactory, Resolver,
    Store, StoreError,
};
use duckly_protocol::{Event, Level};
use tokio::sync::{broadcast, mpsc, watch};
use tokio::task::JoinHandle;

use crate::EngineHandle;
use crate::actor::Actor;
use crate::decorators::CacheConfig;
use crate::images::{ImageConfig, Images};
use crate::trace::RingTrace;

/// The engine could not start.
#[derive(Debug)]
pub enum BuildError {
    /// No store was given.
    MissingStore,
    /// No provider factory was given.
    MissingFactory,
    /// Loading saved data failed.
    Store(StoreError),
}

impl fmt::Display for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingStore => f.write_str("no store configured"),
            Self::MissingFactory => f.write_str("no provider factory configured"),
            Self::Store(e) => write!(f, "could not load saved data: {e}"),
        }
    }
}

impl std::error::Error for BuildError {}

/// A running engine. Dropping it (and every handle) stops it.
pub struct Engine {
    handle: EngineHandle,
    task: JoinHandle<()>,
}

impl Engine {
    /// Starts configuring an engine.
    pub fn builder() -> EngineBuilder {
        EngineBuilder::default()
    }

    /// A handle to talk to the engine.
    pub fn handle(&self) -> EngineHandle {
        self.handle.clone()
    }

    /// Stops the engine: running requests are aborted, queued writes are flushed, and
    /// downloads save their progress (call it before the runtime ends).
    pub async fn shutdown(self) {
        let downloads = self.handle.downloads.clone();
        self.handle.shutdown();
        drop(self.handle);
        let _ = self.task.await;
        downloads.shutdown().await;
    }
}

/// Collects the ports and settings.
pub struct EngineBuilder {
    store: Option<Arc<dyn Store>>,
    factory: Option<Arc<dyn ProviderFactory>>,
    resolvers: Vec<Arc<dyn Resolver>>,
    gateway: Arc<dyn GatewayPort>,
    config: Config,
    rankers: Rankers,
    cache: CacheConfig,
    trace_capacity: usize,
    transport: Option<Arc<dyn HttpTransport>>,
    images: ImageConfig,
    downloads: Arc<dyn Downloads>,
}

impl Default for EngineBuilder {
    fn default() -> Self {
        Self {
            store: None,
            factory: None,
            resolvers: Vec::new(),
            gateway: Arc::new(NoGateway),
            config: Config::default(),
            rankers: Rankers::default(),
            cache: CacheConfig::default(),
            trace_capacity: 50,
            transport: None,
            images: ImageConfig::default(),
            downloads: Arc::new(NoDownloads),
        }
    }
}

impl EngineBuilder {
    /// Where user data is saved.
    pub fn store(mut self, store: Arc<dyn Store>) -> Self {
        self.store = Some(store);
        self
    }

    /// How providers are probed and built.
    pub fn factory(mut self, factory: Arc<dyn ProviderFactory>) -> Self {
        self.factory = Some(factory);
        self
    }

    /// Adds a resolver; the first one that can resolve a source wins.
    pub fn resolver(mut self, resolver: Arc<dyn Resolver>) -> Self {
        self.resolvers.push(resolver);
        self
    }

    /// Serves byte sources to players. `NoGateway` by default: bytes-only streams then
    /// fail with `Unsupported(NeedsGateway)`.
    pub fn gateway(mut self, gateway: Arc<dyn GatewayPort>) -> Self {
        self.gateway = gateway;
        self
    }

    /// Core settings.
    pub fn config(mut self, config: Config) -> Self {
        self.config = config;
        self
    }

    /// Attribute parser and scorers.
    pub fn rankers(mut self, rankers: Rankers) -> Self {
        self.rankers = rankers;
        self
    }

    /// Answer cache settings.
    pub fn cache(mut self, cache: CacheConfig) -> Self {
        self.cache = cache;
        self
    }

    /// The HTTP transport used for images (`EngineHandle::fetch_image`). Without it,
    /// image requests fail as unsupported.
    pub fn transport(mut self, transport: Arc<dyn HttpTransport>) -> Self {
        self.transport = Some(transport);
        self
    }

    /// Downloaded files (torrents) front ends can list, keep, seed and remove.
    /// `NoDownloads` by default.
    pub fn downloads(mut self, downloads: Arc<dyn Downloads>) -> Self {
        self.downloads = downloads;
        self
    }

    /// Image size, time and cache limits.
    pub fn images(mut self, images: ImageConfig) -> Self {
        self.images = images;
        self
    }

    /// Loads saved data and starts the engine. Must be called inside a tokio runtime.
    pub async fn build(self) -> Result<Engine, BuildError> {
        let store = self.store.ok_or(BuildError::MissingStore)?;
        let factory = self.factory.ok_or(BuildError::MissingFactory)?;
        let snapshot = store.load_snapshot().await.map_err(BuildError::Store)?;
        let mut config = self.config;
        for resolver in &self.resolvers {
            config
                .resolvable
                .extend(resolver.source_kinds().iter().map(|k| (*k).to_string()));
        }

        let (inbox_tx, inbox_rx) = mpsc::channel(1024);
        let (ctl_tx, ctl_rx) = mpsc::unbounded_channel();
        let (internal_tx, internal_rx) = mpsc::unbounded_channel();
        let (writer_tx, mut writer_rx) = mpsc::unbounded_channel();
        let (events, _) = broadcast::channel(256);
        let (revision_tx, revision_rx) = watch::channel(0);
        let views = Arc::new(Mutex::new(HashMap::new()));
        let trace = Arc::new(RingTrace::new(self.trace_capacity));

        // Single ordered writer: failures become notices, never crashes.
        let writer_events = events.clone();
        let writer_task = tokio::spawn(async move {
            while let Some(op) = writer_rx.recv().await {
                if let Err(error) = store.apply(op).await {
                    let _ = writer_events.send(Event::Notice {
                        level: Level::Error,
                        message: error.to_string(),
                    });
                }
            }
        });

        let mut actor = Actor {
            state: State::new(config),
            rankers: self.rankers,
            providers: HashMap::new(),
            factory,
            resolvers: self.resolvers,
            gateway: self.gateway,
            downloads: self.downloads.clone(),
            cache: self.cache,
            trace: trace.clone(),
            tasks: HashMap::new(),
            timers: HashMap::new(),
            internal: internal_tx,
            writer: Some(writer_tx),
            events: events.clone(),
            views: views.clone(),
            revision: revision_tx,
        };
        actor.step(Msg::Loaded(snapshot));
        let task = tokio::spawn(actor.run_loop(inbox_rx, ctl_rx, internal_rx, writer_task));

        let handle = EngineHandle {
            inbox: inbox_tx,
            ctl: ctl_tx,
            views,
            events,
            next_query: Arc::new(AtomicU64::new(0)),
            trace,
            revision: revision_rx,
            images: Arc::new(Images::new(self.transport, self.images)),
            downloads: self.downloads,
        };
        Ok(Engine { handle, task })
    }
}
