//! `DirectUrlResolver`: plain http(s)/rtmp stream URLs play as they are.

use async_trait::async_trait;
use duckly_model::StreamSource;
use duckly_ports::{
    Purpose, ResolveCtx, ResolveError, Resolved, Resolver, Trust, UrlVetter, VetContext,
};

use crate::DefaultUrlVetter;

/// Resolves `StreamSource::Url` to itself after the URL passed the vetter.
#[derive(Debug, Clone, Copy, Default)]
pub struct DirectUrlResolver;

#[async_trait]
impl Resolver for DirectUrlResolver {
    fn can_resolve(&self, src: &StreamSource) -> bool {
        matches!(src, StreamSource::Url { .. })
    }

    async fn resolve(
        &self,
        src: &StreamSource,
        ctx: &ResolveCtx,
    ) -> Result<Resolved, ResolveError> {
        let StreamSource::Url { url } = src else {
            return Err(ResolveError::NoResolver(src.label().to_string()));
        };
        let vet = VetContext {
            trust: Trust::Remote,
            purpose: Purpose::Stream,
        };
        DefaultUrlVetter
            .vet(url, vet)
            .map_err(|v| ResolveError::Failed(format!("stream URL rejected: {v:?}")))?;
        Ok(Resolved::Direct {
            url: url.clone(),
            headers: ctx.headers.clone(),
        })
    }
}
