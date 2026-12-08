//! Manifest wire types and tolerant parsing.

use std::collections::BTreeMap;

use duckly_model::{Parsed, Warning};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::Value;

/// The manifest could not be used at all.
#[derive(Debug, thiserror::Error)]
pub enum ManifestError {
    /// Not JSON, or a required top-level field is missing or has the wrong type.
    #[error("invalid manifest: {0}")]
    Invalid(#[from] serde_json::Error),
}

/// A resource in `resources`: either a bare name or an object with its own types.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum ResourceEntry {
    /// Just a name, e.g. `"catalog"`; inherits `types` and `idPrefixes` from the root.
    Name(String),
    /// A full object with optional own `types` and `idPrefixes`.
    Full(ResourceObject),
}

/// Object form of a resource entry.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceObject {
    /// Resource name, e.g. `"stream"`.
    pub name: String,
    /// Content types, if different from the root.
    #[serde(default)]
    pub types: Option<Vec<String>>,
    /// Id prefixes, if different from the root.
    #[serde(default)]
    pub id_prefixes: Option<Vec<String>>,
}

/// An extra parameter of a catalog.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtraEntry {
    /// Name of the extra, e.g. `"search"`.
    pub name: String,
    /// Whether it must be sent.
    #[serde(default)]
    pub is_required: bool,
    /// Allowed values; empty means any.
    #[serde(default)]
    pub options: Vec<String>,
    /// How many options may be chosen at once.
    #[serde(default)]
    pub options_limit: Option<u32>,
}

/// A catalog (or addon catalog) as declared in the manifest.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogEntry {
    /// Content type of the catalog (`type` in JSON).
    #[serde(rename = "type")]
    pub content_type: String,
    /// Catalog id.
    pub id: String,
    /// Display name.
    #[serde(default)]
    pub name: Option<String>,
    /// Extras in the current format.
    #[serde(default)]
    pub extra: Vec<ExtraEntry>,
    /// Legacy: names of supported extras.
    #[serde(default)]
    pub extra_supported: Vec<String>,
    /// Legacy: names of required extras.
    #[serde(default)]
    pub extra_required: Vec<String>,
}

/// Yes/no hints about the addon.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BehaviorHints {
    /// The addon has a configuration page.
    pub configurable: bool,
    /// The addon does not work until configured.
    pub configuration_required: bool,
    /// The addon declares adult content.
    pub adult: bool,
    /// The addon serves peer-to-peer content.
    pub p2p: bool,
}

/// A manifest after tolerant parsing.
#[derive(Debug, Clone, PartialEq)]
pub struct Manifest {
    /// Addon id, e.g. `org.example.addon`.
    pub id: String,
    /// Addon version.
    pub version: String,
    /// Addon name.
    pub name: String,
    /// Description.
    pub description: Option<String>,
    /// Logo URL as given (checked when it becomes a descriptor).
    pub logo: Option<String>,
    /// Resources the addon serves.
    pub resources: Vec<ResourceEntry>,
    /// Root content types.
    pub types: Vec<String>,
    /// Root id prefixes.
    pub id_prefixes: Option<Vec<String>>,
    /// Catalogs.
    pub catalogs: Vec<CatalogEntry>,
    /// Addon catalogs (lists of other addons).
    pub addon_catalogs: Vec<CatalogEntry>,
    /// Behavior hints.
    pub behavior_hints: BehaviorHints,
    /// Every field we do not model, kept as-is.
    pub unknown: BTreeMap<String, Value>,
}

/// Top level as it appears on the wire. Lists stay as raw values so that
/// each item can fail on its own.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawManifest {
    id: String,
    version: String,
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    logo: Option<Value>,
    resources: Vec<Value>,
    types: Vec<String>,
    #[serde(default)]
    id_prefixes: Option<Vec<String>>,
    #[serde(default)]
    catalogs: Vec<Value>,
    #[serde(default)]
    addon_catalogs: Vec<Value>,
    #[serde(default)]
    behavior_hints: Option<Value>,
    #[serde(flatten)]
    unknown: BTreeMap<String, Value>,
}

/// Converts each item on its own; a bad item becomes a warning and is skipped.
fn parse_items<T: DeserializeOwned>(
    raw: Vec<Value>,
    path: &str,
    warnings: &mut Vec<Warning>,
) -> Vec<T> {
    let mut items = Vec::new();
    for (i, value) in raw.into_iter().enumerate() {
        match serde_json::from_value(value) {
            Ok(item) => items.push(item),
            Err(e) => warnings.push(Warning::new(format!("{path}[{i}]"), e.to_string())),
        }
    }
    items
}

/// Converts one optional value; on failure falls back to the default and warns.
pub(crate) fn lenient<T: DeserializeOwned + Default>(
    raw: Option<Value>,
    path: &str,
    warnings: &mut Vec<Warning>,
) -> T {
    let Some(value) = raw else {
        return T::default();
    };
    match serde_json::from_value(value) {
        Ok(parsed) => parsed,
        Err(e) => {
            warnings.push(Warning::new(path, e.to_string()));
            T::default()
        }
    }
}

/// Parses a manifest body. Fails only when the top level is unusable.
pub fn parse_manifest(body: &[u8]) -> Result<Parsed<Manifest>, ManifestError> {
    let raw: RawManifest = serde_json::from_slice(body)?;
    let mut warnings = Vec::new();

    let resources = parse_items(raw.resources, "resources", &mut warnings);
    let catalogs = parse_items(raw.catalogs, "catalogs", &mut warnings);
    let addon_catalogs = parse_items(raw.addon_catalogs, "addonCatalogs", &mut warnings);
    let behavior_hints = lenient(raw.behavior_hints, "behaviorHints", &mut warnings);

    let manifest = Manifest {
        id: raw.id,
        version: raw.version,
        name: raw.name,
        description: raw.description,
        logo: lenient::<Option<String>>(raw.logo, "logo", &mut warnings),
        resources,
        types: raw.types,
        id_prefixes: raw.id_prefixes,
        catalogs,
        addon_catalogs,
        behavior_hints,
        unknown: raw.unknown,
    };
    Ok(Parsed::with_warnings(manifest, warnings))
}
