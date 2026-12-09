//! `Resolver` for `StreamSource::Torrent`.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use duckly_model::{StreamSource, Url};
use duckly_ports::{HostCheck, ResolveCtx, ResolveError, Resolved, Resolver, UrlVetter};
use tokio::task::JoinSet;

use crate::backend::{StreamOptions, TorrentBackend};
use crate::select::choose_file;
use crate::spec::TorrentSpec;

/// Resolver settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TorrentConfig {
    /// How long to wait for the torrent's metadata from peers.
    pub metadata_timeout: Duration,
}

impl Default for TorrentConfig {
    /// 30 s for metadata.
    fn default() -> Self {
        Self {
            metadata_timeout: Duration::from_secs(30),
        }
    }
}

/// Turns a torrent stream into bytes of the chosen file, for the gateway to serve.
pub struct TorrentResolver {
    backend: Arc<dyn TorrentBackend>,
    vetter: Arc<dyn UrlVetter>,
    hosts: Arc<dyn HostCheck>,
    cfg: TorrentConfig,
}

impl TorrentResolver {
    /// A resolver over a BitTorrent backend. `vetter` checks the addon's tracker URLs,
    /// `hosts` checks with DNS that tracker names lead to public addresses only.
    pub fn new(
        backend: Arc<dyn TorrentBackend>,
        vetter: Arc<dyn UrlVetter>,
        hosts: Arc<dyn HostCheck>,
        cfg: TorrentConfig,
    ) -> Self {
        Self {
            backend,
            vetter,
            hosts,
            cfg,
        }
    }

    /// Keeps trackers whose names resolve to public addresses only. Literal addresses were
    /// already checked by the vetter. The library resolves again when it announces, so a
    /// name that changes its answer in between is not caught (decision 042).
    async fn public_trackers(&self, trackers: Vec<Url>) -> (Vec<Url>, usize) {
        let mut checks = JoinSet::new();
        for (i, url) in trackers.iter().enumerate() {
            // `udp://` URLs keep their host as text, so literal addresses show up here too.
            if let Some(url::Host::Domain(name)) = url.host() {
                let literal = name.trim_start_matches('[').trim_end_matches(']');
                if literal.parse::<std::net::IpAddr>().is_ok() {
                    continue;
                }
                let hosts = self.hosts.clone();
                let name = name.to_string();
                checks.spawn(async move { (i, hosts.is_public(&name).await) });
            }
        }
        let mut refused = vec![false; trackers.len()];
        while let Some(done) = checks.join_next().await {
            match done {
                Ok((i, public)) => {
                    if let Some(slot) = refused.get_mut(i) {
                        *slot = !public;
                    }
                }
                // A check that panicked tells us nothing: refuse every name.
                Err(_) => return (Vec::new(), trackers.len()),
            }
        }
        let dropped = refused.iter().filter(|r| **r).count();
        let kept = trackers
            .into_iter()
            .zip(refused)
            .filter_map(|(url, refused)| (!refused).then_some(url))
            .collect();
        (kept, dropped)
    }
}

fn failed(message: impl Into<String>) -> ResolveError {
    ResolveError::Failed(message.into())
}

#[async_trait]
impl Resolver for TorrentResolver {
    fn can_resolve(&self, src: &StreamSource) -> bool {
        matches!(src, StreamSource::Torrent { .. })
    }

    fn source_kinds(&self) -> &'static [&'static str] {
        &["torrent"]
    }

    async fn resolve(
        &self,
        src: &StreamSource,
        ctx: &ResolveCtx,
    ) -> Result<Resolved, ResolveError> {
        let mut spec = TorrentSpec::from_source(src, self.vetter.as_ref())
            .map_err(|e| failed(e.to_string()))?;
        let (trackers, dropped) = self
            .public_trackers(std::mem::take(&mut spec.trackers))
            .await;
        spec.trackers = trackers;
        spec.dropped += dropped;
        let wait = self.cfg.metadata_timeout;
        let opened = tokio::time::timeout(wait, self.backend.open(&spec))
            .await
            .map_err(|_| {
                failed(format!(
                    "no torrent metadata from peers within {} s",
                    wait.as_secs()
                ))
            })?
            .map_err(|e| failed(format!("torrent: {}", e.0)))?;
        let index = choose_file(&opened.files, spec.file_idx)
            .ok_or_else(|| failed("the torrent has no files"))?;
        let file = opened
            .files
            .iter()
            .find(|f| f.index == index)
            .ok_or_else(|| failed("the chosen file is missing"))?;
        let opts = StreamOptions {
            keep: ctx.keep,
            title: ctx.title.clone(),
            video: ctx.video.clone(),
        };
        let source = self
            .backend
            .stream(&spec.info_hash, file, &opts)
            .await
            .map_err(|e| failed(format!("torrent: {}", e.0)))?;
        Ok(Resolved::Bytes(source))
    }
}
