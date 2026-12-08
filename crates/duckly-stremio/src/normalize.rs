//! Wire manifest -> domain descriptor (the anti-corruption step).

use duckly_model::{
    Capability, CatalogDescriptor, ContentType, ExtraDef, ProviderDescriptor, ProviderFlags,
    ProviderId, ProviderKind, ResourceKind, Url,
};

use crate::{CatalogEntry, ExtraEntry, Manifest, ResourceEntry};

fn resource_kind(name: &str) -> ResourceKind {
    match name {
        "catalog" => ResourceKind::Catalog,
        "meta" => ResourceKind::Meta,
        "stream" => ResourceKind::Stream,
        "subtitles" => ResourceKind::Subtitles,
        "addon_catalog" => ResourceKind::AddonCatalog,
        other => ResourceKind::Unknown(other.to_string()),
    }
}

fn content_types(names: &[String]) -> Vec<ContentType> {
    names.iter().map(|n| ContentType::new(n.as_str())).collect()
}

/// A bare name inherits types and prefixes from the manifest root;
/// an object uses its own values and falls back to the root per field.
fn capability(entry: &ResourceEntry, manifest: &Manifest) -> Capability {
    let (name, own_types, own_prefixes) = match entry {
        ResourceEntry::Name(name) => (name.as_str(), None, None),
        ResourceEntry::Full(o) => (o.name.as_str(), o.types.as_ref(), o.id_prefixes.as_ref()),
    };
    let types = own_types.unwrap_or(&manifest.types);
    let id_prefixes = own_prefixes.or(manifest.id_prefixes.as_ref()).cloned();

    Capability {
        resource: resource_kind(name),
        types: content_types(types),
        id_prefixes,
    }
}

fn extra_def(e: &ExtraEntry) -> ExtraDef {
    ExtraDef {
        name: e.name.clone(),
        required: e.is_required,
        options: e.options.clone(),
        options_limit: e.options_limit.unwrap_or(1),
    }
}

/// Uses `extra` when present, otherwise rebuilds it from the legacy fields.
fn extras(entry: &CatalogEntry) -> Vec<ExtraDef> {
    if !entry.extra.is_empty() {
        return entry.extra.iter().map(extra_def).collect();
    }

    let mut defs: Vec<ExtraDef> = entry
        .extra_supported
        .iter()
        .map(|name| ExtraDef {
            required: entry.extra_required.contains(name),
            ..ExtraDef::optional(name.as_str())
        })
        .collect();

    for name in &entry.extra_required {
        if !entry.extra_supported.contains(name) {
            defs.push(ExtraDef::mandatory(name.as_str()));
        }
    }
    defs
}

fn catalog(entry: &CatalogEntry) -> CatalogDescriptor {
    CatalogDescriptor::new(
        entry.id.clone(),
        ContentType::new(entry.content_type.as_str()),
        entry.name.clone().unwrap_or_else(|| entry.id.clone()),
        extras(entry),
    )
}

/// Converts a parsed manifest into the domain descriptor.
pub fn to_descriptor(manifest: &Manifest, id: ProviderId) -> ProviderDescriptor {
    ProviderDescriptor {
        id,
        name: manifest.name.clone(),
        version: manifest.version.clone(),
        description: manifest
            .description
            .as_deref()
            .map(str::trim)
            .filter(|d| !d.is_empty())
            .map(str::to_string),
        // Like posters: http/https only here; the engine vets it again when it loads it.
        logo: manifest
            .logo
            .as_deref()
            .and_then(|text| Url::parse(text.trim()).ok())
            .filter(|url| matches!(url.scheme(), "http" | "https")),
        kind: ProviderKind::StremioAddon,
        capabilities: manifest
            .resources
            .iter()
            .map(|r| capability(r, manifest))
            .collect(),
        catalogs: manifest.catalogs.iter().map(catalog).collect(),
        flags: ProviderFlags {
            is_local: false,
            adult: manifest.behavior_hints.adult,
            configurable: manifest.behavior_hints.configurable,
            configuration_required: manifest.behavior_hints.configuration_required,
            send_video_hash: false,
        },
    }
}
