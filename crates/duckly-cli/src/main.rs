//! Developer CLI for duckly. For now a scratch pad that exercises the adapters.

use duckly_model::{ContentType, ProviderId, ResourceKind, eligible};
use duckly_stremio::{parse_manifest, to_descriptor};

const MANIFEST: &str = r#"{
  "id": "org.example.addon",
  "version": "1.0.0",
  "name": "Example Addon",
  "resources": [
    "catalog",
    "meta",
    { "name": "stream", "types": ["movie"], "idPrefixes": ["tt", "kitsu"] }
  ],
  "types": ["movie", "series"],
  "idPrefixes": ["tt"]
}"#;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let parsed = parse_manifest(MANIFEST.as_bytes())?;
    let d = to_descriptor(&parsed.value, ProviderId::new("stremio:example"));

    let cases = [
        (ResourceKind::Stream, "movie", "tt0000001"),
        (ResourceKind::Stream, "series", "tt0108778:1:1"),
        (ResourceKind::Stream, "movie", "tmdb:603"),
        (ResourceKind::Stream, "anime", "kitsu:1"),
        (ResourceKind::Subtitles, "movie", "tt0000001"),
        (ResourceKind::Catalog, "movie", "anything-goes"),
        (ResourceKind::Meta, "series", "tt0108778"),
    ];

    for (res, ty, id) in &cases {
        let verdict = eligible(&d, res, &ContentType::new(*ty), id);
        println!("{res:?} {ty} {id} -> {verdict:?}");
    }

    Ok(())
}
