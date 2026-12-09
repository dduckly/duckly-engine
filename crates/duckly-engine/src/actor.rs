//! The actor: owns the core state, feeds it messages one at a time, runs the effects.
//! No business rules here: if a branch decides *what* to do, it belongs in `duckly-core`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use duckly_core::{Effect, Msg, Rankers, State, TimerId, update, view_with};
use duckly_model::{FailureKind, Phase, ProviderId, QueryId, RequestId};
use duckly_ports::{
    Downloads, GatewayPort, Provider, ProviderError, ProviderFactory, RequestCtx, ResolveCtx,
    ResolveError, Resolver, StoreOp, TraceSink,
};
use duckly_protocol::{Event, Level, View};
use tokio::sync::{broadcast, mpsc, watch};
use tokio::task::{AbortHandle, JoinHandle};

use crate::decorators::{CacheConfig, Cached, Retry, Traced};
use crate::trace::RingTrace;

/// One view slot per live query.
pub(crate) type Views = Arc<Mutex<HashMap<QueryId, watch::Sender<Option<Arc<View>>>>>>;

/// What reaches the actor from outside.
// `Shutdown` is sent once; boxing every message instead would cost an allocation each.
#[allow(clippy::large_enum_variant)]
pub(crate) enum Input {
    Core(Msg),
    Shutdown,
}

/// The engine reads the clock through tokio so tests can pause and advance time.
pub(crate) fn now() -> std::time::Instant {
    tokio::time::Instant::now().into_std()
}

pub(crate) struct Actor {
    pub state: State,
    pub rankers: Rankers,
    pub providers: HashMap<ProviderId, Arc<dyn Provider>>,
    pub factory: Arc<dyn ProviderFactory>,
    pub resolvers: Vec<Arc<dyn Resolver>>,
    pub gateway: Arc<dyn GatewayPort>,
    pub downloads: Arc<dyn Downloads>,
    pub cache: CacheConfig,
    pub trace: Arc<RingTrace>,
    pub tasks: HashMap<RequestId, AbortHandle>,
    pub timers: HashMap<TimerId, AbortHandle>,
    pub internal: mpsc::UnboundedSender<Msg>,
    pub writer: Option<mpsc::UnboundedSender<StoreOp>>,
    pub events: broadcast::Sender<Event>,
    pub views: Views,
    pub revision: watch::Sender<u64>,
}

impl Actor {
    /// Applies one message, publishes changed views, runs the effects.
    pub fn step(&mut self, msg: Msg) {
        match &msg {
            Msg::Response { req, .. }
            | Msg::Probed { req, .. }
            | Msg::Resolved { req, .. }
            | Msg::DownloadOpened { req, .. } => {
                self.tasks.remove(req);
            }
            Msg::Timer(id) => {
                self.timers.remove(id);
            }
            _ => {}
        }
        let now = now();
        let effects = update(&mut self.state, msg, now);
        self.publish(now);
        for effect in effects {
            self.run(effect);
        }
    }

    fn publish(&mut self, now: std::time::Instant) {
        if let Ok(mut views) = self.views.lock() {
            for id in &self.state.touched {
                match view_with(&self.state, *id, now, &self.rankers) {
                    Some(view) => {
                        if let Some(slot) = views.get(id) {
                            slot.send_replace(Some(Arc::new(view)));
                        }
                    }
                    // The query is gone: dropping the sender ends the subscriber's stream.
                    None => {
                        views.remove(id);
                    }
                }
            }
        }
        self.revision.send_replace(self.state.revision);
    }

    fn notice(&self, level: Level, message: String) {
        // No receiver is not an error: nobody is listening right now.
        let _ = self.events.send(Event::Notice { level, message });
    }

    fn run(&mut self, effect: Effect) {
        match effect {
            Effect::Fetch {
                req,
                provider,
                request,
                timeout,
            } => {
                let tx = self.internal.clone();
                let Some(p) = self.providers.get(&provider).cloned() else {
                    let error = ProviderError::new(
                        FailureKind::InvalidRequest {
                            path: "provider".to_string(),
                        },
                        "provider is not loaded",
                    );
                    let _ = tx.send(Msg::Response {
                        req,
                        elapsed: std::time::Duration::ZERO,
                        result: Err(error),
                    });
                    return;
                };
                let task = tokio::spawn(async move {
                    let started = tokio::time::Instant::now();
                    let ctx = RequestCtx { request_id: req };
                    let result = match tokio::time::timeout(timeout, p.fetch(request, &ctx)).await {
                        Ok(result) => result,
                        Err(_) => Err(ProviderError::new(
                            FailureKind::Timeout {
                                phase: Phase::Overall,
                            },
                            "no answer in time",
                        )),
                    };
                    let _ = tx.send(Msg::Response {
                        req,
                        elapsed: started.elapsed(),
                        result,
                    });
                });
                self.tasks.insert(req, task.abort_handle());
            }
            Effect::Cancel { req } => {
                if let Some(task) = self.tasks.remove(&req) {
                    task.abort();
                }
            }
            Effect::SetTimer { id, at } => {
                if let Some(old) = self.timers.remove(&id) {
                    old.abort();
                }
                let tx = self.internal.clone();
                let task = tokio::spawn(async move {
                    tokio::time::sleep_until(tokio::time::Instant::from_std(at)).await;
                    let _ = tx.send(Msg::Timer(id));
                });
                self.timers.insert(id, task.abort_handle());
            }
            Effect::CancelTimer(id) => {
                if let Some(task) = self.timers.remove(&id) {
                    task.abort();
                }
            }
            Effect::Probe { req, url, local } => {
                let tx = self.internal.clone();
                let factory = self.factory.clone();
                let task = tokio::spawn(async move {
                    let result = factory.probe(&url, local).await;
                    let _ = tx.send(Msg::Probed { req, result });
                });
                self.tasks.insert(req, task.abort_handle());
            }
            Effect::Resolve {
                req,
                source,
                headers,
                keep,
                title,
                video,
            } => {
                let tx = self.internal.clone();
                let resolver = self
                    .resolvers
                    .iter()
                    .find(|r| r.can_resolve(&source))
                    .cloned();
                let task = tokio::spawn(async move {
                    let result = match resolver {
                        Some(r) => {
                            r.resolve(
                                &source,
                                &ResolveCtx {
                                    headers,
                                    keep,
                                    title,
                                    video,
                                },
                            )
                            .await
                        }
                        None => Err(ResolveError::NoResolver(source.label().to_string())),
                    };
                    let _ = tx.send(Msg::Resolved { req, result });
                });
                self.tasks.insert(req, task.abort_handle());
            }
            Effect::OpenDownload { req, id } => {
                let tx = self.internal.clone();
                let downloads = self.downloads.clone();
                let task = tokio::spawn(async move {
                    let result = downloads
                        .source(&id)
                        .await
                        .map_err(crate::handle::download_error);
                    let _ = tx.send(Msg::DownloadOpened { req, result });
                });
                self.tasks.insert(req, task.abort_handle());
            }
            Effect::Publish { req, source, meta } => {
                let tx = self.internal.clone();
                let gateway = self.gateway.clone();
                let task = tokio::spawn(async move {
                    let result = gateway.publish(source.0, meta).await;
                    let _ = tx.send(Msg::Published { req, result });
                });
                self.tasks.insert(req, task.abort_handle());
            }
            Effect::Unpublish(session) => {
                let gateway = self.gateway.clone();
                tokio::spawn(async move { gateway.close(&session).await });
            }
            Effect::Persist(mut op) => {
                // The core has no wall clock; saves that need a time get it here.
                match &mut op {
                    StoreOp::UpsertProgress(progress) => {
                        progress.updated_at = Some(wall_clock());
                    }
                    StoreOp::LibraryAdd(item) => item.added_at = Some(wall_clock()),
                    _ => {}
                }
                if let Some(writer) = &self.writer {
                    let _ = writer.send(op);
                }
            }
            Effect::Emit(event) => {
                let _ = self.events.send(event);
            }
            Effect::RegisterProvider(stored) => match self.factory.build(&stored) {
                Ok(provider) => {
                    let sink: Arc<dyn TraceSink> = self.trace.clone();
                    let retry: Arc<dyn Provider> = Arc::new(Retry::new(provider));
                    let cached: Arc<dyn Provider> =
                        Arc::new(Cached::new(retry, self.cache.clone()));
                    let traced: Arc<dyn Provider> = Arc::new(Traced::new(cached, sink));
                    self.providers.insert(stored.descriptor.id.clone(), traced);
                }
                Err(error) => self.notice(
                    Level::Error,
                    format!(
                        "could not load `{}`: {}",
                        stored.descriptor.name, error.detail
                    ),
                ),
            },
            Effect::UnregisterProvider(id) => {
                self.providers.remove(&id);
            }
        }
    }

    /// Runs until every handle is gone or `Shutdown` arrives.
    pub async fn run_loop(
        mut self,
        mut inbox: mpsc::Receiver<Input>,
        mut ctl: mpsc::UnboundedReceiver<Input>,
        mut internal: mpsc::UnboundedReceiver<Msg>,
        writer_task: JoinHandle<()>,
    ) {
        let (mut inbox_open, mut ctl_open) = (true, true);
        loop {
            if !inbox_open && !ctl_open {
                break;
            }
            // Control first (unsubscribe must win), then results, then new commands.
            let input = tokio::select! {
                biased;
                m = ctl.recv(), if ctl_open => match m {
                    Some(input) => input,
                    None => { ctl_open = false; continue; }
                },
                m = internal.recv() => match m {
                    Some(msg) => Input::Core(msg),
                    None => break,
                },
                m = inbox.recv(), if inbox_open => match m {
                    Some(input) => input,
                    None => { inbox_open = false; continue; }
                },
            };
            match input {
                Input::Core(msg) => self.step(msg),
                Input::Shutdown => break,
            }
        }

        // Shutdown: stop all work, then let the writer flush what is queued.
        for task in self.tasks.values().chain(self.timers.values()) {
            task.abort();
        }
        self.writer = None;
        let _ = writer_task.await;
    }
}

/// Milliseconds since the Unix epoch (0 if the system clock is before it).
fn wall_clock() -> duckly_model::Timestamp {
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0);
    duckly_model::Timestamp::from_unix_millis(millis)
}
