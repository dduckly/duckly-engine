//! Developer CLI for duckly. For now a scratch pad that exercises the adapters.

use duckly_model::ProviderId;
use duckly_stremio::{parse_manifest, to_descriptor};

const MANIFEST: &str = r#"{
  "id": "org.example.addon",
  "version": "1.0.0",
  "name": "Example Addon",
  "resources": [
    "catalog",
    "meta",
    { "name": "stream", "types": ["movie"], "idPrefixes": ["kitsu"] }
  ],
  "types": ["movie", "series"],
  "idPrefixes": ["tt"],
  "catalogs": [
    { "type": "movie", "id": "top", "name": "Top Movies",
      "extra": [ { "name": "search" }, { "name": "skip" } ] },
    { "type": "series", "id": "legacy",
      "extraSupported": ["search", "skip"], "extraRequired": ["search"] },
    { "type": "movie", "id": "by-genre",
      "extra": [ { "name": "genre", "isRequired": true, "options": ["Drama", "Comedy"] } ] }
  ],
  "behaviorHints": { "adult": true }
}"#;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let parsed = parse_manifest(MANIFEST.as_bytes())?;
    let d = to_descriptor(&parsed.value, ProviderId::new("stremio:example"));

    println!("{} ({}) v{} kind={:?}", d.name, d.id, d.version, d.kind);

    println!("capabilities:");
    for cap in &d.capabilities {
        let types: Vec<&str> = cap.types.iter().map(|t| t.as_str()).collect();
        println!(
            "  {:?} types={types:?} prefixes={:?}",
            cap.resource, cap.id_prefixes
        );
    }

    println!("catalogs:");
    for c in &d.catalogs {
        let extras: Vec<String> = c
            .extras
            .iter()
            .map(|e| format!("{}{}", e.name, if e.required { "*" } else { "" }))
            .collect();
        println!(
            "  {} ({}) [{:?}] extras={extras:?}",
            c.catalog_id, c.name, c.role
        );
    }

    println!("flags: {:?}", d.flags);
    println!("warnings: {}", parsed.warnings.len());

    Ok(())
}
