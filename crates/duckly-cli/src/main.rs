//! Developer CLI for duckly. For now a scratch pad that exercises the ports.

use std::sync::Arc;

use async_trait::async_trait;
use bytes::Bytes;
use duckly_model::Phase;
use duckly_ports::{
    HttpRequest, HttpResponse, HttpTransport, Limits, ProviderError, Timings, TransportError,
};
use duckly_stremio::parse_manifest;
use url::Url;

const MANIFEST: &str = r#"{
  "id": "org.example.addon", "version": "1.0.0", "name": "Example Addon",
  "resources": ["catalog"], "types": ["movie"]
}"#;

/// Answers from memory, depending on the path. Replaced by the testkit's `FakeTransport` later.
struct FakeTransport;

fn response(status: u16, body: &'static str) -> HttpResponse {
    HttpResponse {
        status,
        headers: vec![("Content-Type".to_string(), "application/json".to_string())],
        body: Bytes::from_static(body.as_bytes()),
        timings: Timings::default(),
    }
}

#[async_trait]
impl HttpTransport for FakeTransport {
    async fn get(&self, req: HttpRequest) -> Result<HttpResponse, TransportError> {
        let path = req.url.path();
        if path.ends_with("/manifest.json") {
            Ok(response(200, MANIFEST))
        } else if path.contains("/slow/") {
            Err(TransportError::Timeout(Phase::FirstByte))
        } else {
            Ok(response(404, "{}"))
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let transport: Arc<dyn HttpTransport> = Arc::new(FakeTransport);

    let targets = [
        (
            "manifest",
            "https://host.example.invalid/secret-token/manifest.json",
        ),
        ("slow", "https://host.example.invalid/slow/x.json"),
        ("nothing", "https://host.example.invalid/nothing.json"),
    ];

    for (name, url) in targets {
        let req = HttpRequest::get(Url::parse(url)?, Limits::manifest());
        if name == "manifest" {
            println!("{req:?}");
        }

        match futures::executor::block_on(transport.get(req)) {
            Ok(resp) => {
                println!(
                    "{name}: {} {} success={}",
                    resp.status,
                    resp.header("content-type").unwrap_or("-"),
                    resp.is_success()
                );
                if resp.is_success() {
                    let parsed = parse_manifest(&resp.body)?;
                    println!("  parsed: {} v{}", parsed.value.name, parsed.value.version);
                }
            }
            Err(e) => {
                let provider_error = ProviderError::from(e);
                println!(
                    "{name}: failed: {provider_error} | counts against health: {}",
                    provider_error.kind.counts_against_health()
                );
            }
        }
    }

    Ok(())
}
