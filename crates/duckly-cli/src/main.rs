//! Developer CLI for duckly. For now a scratch pad that exercises the ports.

use std::sync::Arc;

use async_trait::async_trait;
use duckly_model::{
    ContentType, Extras, FailureKind, MediaPreview, MediaRef, Page, Parsed, ProviderDescriptor,
    ProviderFlags, ProviderId, ProviderKind, RequestId, VideoRef,
};
use duckly_ports::{Provider, ProviderError, ProviderRequest, ProviderResponse, RequestCtx};

/// A provider that answers from memory. Replaced by the testkit's `FakeProvider` later.
struct FakeProvider {
    descriptor: ProviderDescriptor,
}

impl FakeProvider {
    fn new() -> Self {
        Self {
            descriptor: ProviderDescriptor {
                id: ProviderId::new("fake:1"),
                name: "Fake".to_string(),
                version: "0.0.1".to_string(),
                kind: ProviderKind::Other("fake".to_string()),
                capabilities: Vec::new(),
                catalogs: Vec::new(),
                flags: ProviderFlags::default(),
            },
        }
    }
}

#[async_trait]
impl Provider for FakeProvider {
    fn descriptor(&self) -> &ProviderDescriptor {
        &self.descriptor
    }

    async fn fetch(
        &self,
        req: ProviderRequest,
        _ctx: &RequestCtx,
    ) -> Result<Parsed<ProviderResponse>, ProviderError> {
        match req {
            ProviderRequest::Catalog {
                content_type,
                extras,
                ..
            } => {
                let item = MediaPreview {
                    media: MediaRef::new(content_type, "tt0000001"),
                    title: "Fake Film".to_string(),
                    poster: None,
                    poster_shape: None,
                    year_text: None,
                    provider: self.descriptor.id.clone(),
                };
                let page = Page::from_items(vec![item], extras.skip.unwrap_or(0));
                Ok(Parsed::clean(ProviderResponse::Catalog(page)))
            }
            ProviderRequest::Meta(_) => Err(ProviderError::new(
                FailureKind::HttpStatus(503),
                "fake: meta is down",
            )),
            _ => Err(ProviderError::new(
                FailureKind::HttpStatus(404),
                "fake: not implemented",
            )),
        }
    }
}

fn main() {
    let provider: Arc<dyn Provider> = Arc::new(FakeProvider::new());
    let ctx = RequestCtx {
        request_id: RequestId(1),
    };
    let descriptor = provider.descriptor();
    println!("provider: {} ({})", descriptor.name, descriptor.id);

    let requests = [
        (
            "catalog",
            ProviderRequest::Catalog {
                content_type: ContentType::movie(),
                catalog_id: "top".to_string(),
                extras: Extras {
                    skip: Some(100),
                    ..Default::default()
                },
            },
        ),
        (
            "meta",
            ProviderRequest::Meta(MediaRef::new(ContentType::movie(), "tt0000001")),
        ),
        (
            "streams",
            ProviderRequest::Streams(VideoRef::new(ContentType::movie(), "tt0000001")),
        ),
    ];

    for (name, request) in requests {
        match futures::executor::block_on(provider.fetch(request, &ctx)) {
            Ok(parsed) => match parsed.value {
                ProviderResponse::Catalog(page) => println!(
                    "{name} -> {} items, next_skip={:?}",
                    page.items.len(),
                    page.next_skip
                ),
                _ => println!("{name} -> some other response"),
            },
            Err(e) => println!(
                "{name} -> failed: {:?} ({e}), counts against health: {}",
                e.kind,
                e.kind.counts_against_health()
            ),
        }
    }
}
