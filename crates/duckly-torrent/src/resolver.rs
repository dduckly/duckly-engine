//! `Resolver` for `StreamSource::Torrent`.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use duckly_model::StreamSource;
use duckly_ports::{ResolveCtx, ResolveError, Resolved, Resolver, UrlVetter};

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
    cfg: TorrentConfig,
}

impl TorrentResolver {
    /// A resolver over a BitTorrent backend; `vetter` checks the addon's trackers.
    pub fn new(
        backend: Arc<dyn TorrentBackend>,
        vetter: Arc<dyn UrlVetter>,
        cfg: TorrentConfig,
    ) -> Self {
        Self {
            backend,
            vetter,
            cfg,
        }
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
        let spec = TorrentSpec::from_source(src, self.vetter.as_ref())
            .map_err(|e| failed(e.to_string()))?;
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
        };
        let source = self
            .backend
            .stream(&spec.info_hash, file, &opts)
            .await
            .map_err(|e| failed(format!("torrent: {}", e.0)))?;
        Ok(Resolved::Bytes(source))
    }
}
