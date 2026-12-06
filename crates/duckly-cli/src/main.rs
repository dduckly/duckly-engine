//! Developer CLI for duckly. For now a scratch pad that exercises the adapters.

use std::collections::BTreeSet;

use duckly_model::{ProviderId, StreamSource};
use duckly_stremio::parse_streams;

const STREAMS: &str = r#"{ "streams": [
  { "url": "https://example.invalid/v/1.mp4", "name": "Example 1080p",
    "description": "1080p H264 AAC 2.1 GB", "title": "old title",
    "behaviorHints": { "bingeGroup": "example-1080p", "videoHash": "8e245d9679d31e12",
                       "videoSize": 2254857830, "filename": "Example.Film.1999.mkv" } },
  { "url": "http://example.invalid/v/2.mkv", "name": "Needs headers",
    "behaviorHints": { "notWebReady": true,
                       "proxyHeaders": { "request": { "User-Agent": "duckly" } } } },
  { "ytId": "abc123XYZ00", "name": "YouTube" },
  { "externalUrl": "https://example.invalid/watch/1", "name": "Open in browser" },
  { "infoHash": "0123456789abcdef0123456789abcdef01234567", "fileIdx": 1,
    "name": "Parsed only", "sources": ["tracker:udp://t.example.invalid:1337"] },
  { "url": "ftp://example.invalid/v/3.mp4", "name": "Bad scheme" },
  { "url": 42, "name": "Wrong type" },
  { "name": "No source" }
] }"#;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let provider = ProviderId::new("stremio:example");
    let parsed = parse_streams(STREAMS.as_bytes(), &provider)?;
    let items = &parsed.value;

    println!("streams: {}", items.len());
    for c in items {
        println!(
            "{:<9} {:<16} title={:?}",
            c.source.label(),
            c.raw_name.as_deref().unwrap_or("-"),
            c.raw_title
        );
    }

    for c in items.iter().take(2) {
        println!("{:?}", c.hints);
    }
    if let Some(c) = items
        .iter()
        .find(|c| matches!(c.source, StreamSource::Torrent { .. }))
    {
        println!("{:?}", c.source);
    }

    let ids: BTreeSet<_> = items.iter().map(|c| c.id.clone()).collect();
    println!("ids distinct: {}", ids.len() == items.len());

    println!("warnings ({}):", parsed.warnings.len());
    for w in &parsed.warnings {
        println!("  {}: {}", w.path, w.message);
    }

    Ok(())
}
