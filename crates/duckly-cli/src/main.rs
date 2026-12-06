//! Developer CLI for duckly. For now a scratch pad that exercises the adapters.

use duckly_stremio::parse_manifest;

/// Synthetic manifest with three deliberate problems.
const MANIFEST: &str = r#"{
  "id": "org.example.addon",
  "version": "1.0.0",
  "name": "Example Addon",
  "resources": [
    "catalog",
    "meta",
    { "name": "stream", "types": ["movie", "series"], "idPrefixes": ["tt"] },
    42
  ],
  "types": ["movie", "series"],
  "catalogs": [
    { "type": "movie", "id": "top", "name": "Top Movies",
      "extra": [ { "name": "search", "isRequired": false }, { "name": "skip" } ] },
    { "id": "broken" }
  ],
  "logo": "https://example.invalid/logo.png",
  "futureField": { "hello": "world" },
  "behaviorHints": { "configurable": true }
}"#;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let parsed = parse_manifest(MANIFEST.as_bytes())?;
    let manifest = &parsed.value;

    println!("{} v{} ({})", manifest.name, manifest.version, manifest.id);

    println!("resources ({}):", manifest.resources.len());
    for resource in &manifest.resources {
        println!("  {resource:?}");
    }

    println!("catalogs ({}):", manifest.catalogs.len());
    for catalog in &manifest.catalogs {
        let extras: Vec<&str> = catalog.extra.iter().map(|e| e.name.as_str()).collect();
        println!(
            "  {}/{} extras={extras:?}",
            catalog.content_type, catalog.id
        );
    }

    println!("configurable: {}", manifest.behavior_hints.configurable);
    println!(
        "unknown fields: {:?}",
        manifest.unknown.keys().collect::<Vec<_>>()
    );

    println!("warnings ({}):", parsed.warnings.len());
    for w in &parsed.warnings {
        println!("  {}: {}", w.path, w.message);
    }

    Ok(())
}
