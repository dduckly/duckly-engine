//! Descriptors: what a provider can do, expressed as data.

use serde::{Deserialize, Serialize};

use crate::{ContentType, ProviderId, Url};

/// Kind of resource a provider can serve.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceKind {
    /// Lists of media items.
    Catalog,
    /// Details of one media item.
    Meta,
    /// Playable sources for a video.
    Stream,
    /// Subtitles for a video.
    Subtitles,
    /// Lists of other addons.
    AddonCatalog,
    /// A resource name we do not know (kept, never dropped).
    Unknown(String),
}

/// One thing a provider can do: a resource for some types and id prefixes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capability {
    /// Which resource this is about.
    pub resource: ResourceKind,
    /// Content types the provider handles for this resource.
    pub types: Vec<ContentType>,
    /// Accepted id prefixes. `None` means any id. Ignored for catalogs.
    pub id_prefixes: Option<Vec<String>>,
}

/// An extra parameter a catalog accepts (e.g. `search`, `genre`, `skip`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtraDef {
    /// Name of the extra.
    pub name: String,
    /// Whether the catalog cannot be requested without it.
    pub required: bool,
    /// Allowed values. Empty means any value.
    pub options: Vec<String>,
    /// How many options may be chosen at once.
    pub options_limit: u32,
}

impl ExtraDef {
    /// An extra the caller may leave out.
    pub fn optional(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            required: false,
            options: Vec::new(),
            options_limit: 1,
        }
    }

    /// An extra the caller must always send.
    pub fn mandatory(name: impl Into<String>) -> Self {
        Self {
            required: true,
            ..Self::optional(name)
        }
    }
}

/// How a catalog should be used by the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CatalogRole {
    /// No required extras: a shelf on the home screen.
    Feed,
    /// Has an optional `search`: usable as a shelf and for search.
    Searchable,
    /// `search` is required: usable for search only.
    SearchOnly,
    /// Needs some other required input: only for discover with user input.
    NeedsInput,
}

impl CatalogRole {
    /// Derives the role from the catalog's extras.
    pub fn from_extras(extras: &[ExtraDef]) -> Self {
        let other_required = extras.iter().any(|e| e.required && e.name != "search");
        if other_required {
            return Self::NeedsInput;
        }
        match extras.iter().find(|e| e.name == "search") {
            Some(search) if search.required => Self::SearchOnly,
            Some(_) => Self::Searchable,
            None => Self::Feed,
        }
    }
}

/// A catalog offered by a provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogDescriptor {
    /// Id of the catalog, unique within the provider and type.
    pub catalog_id: String,
    /// Type of items in the catalog.
    pub content_type: ContentType,
    /// Human-readable name.
    pub name: String,
    /// Extras the catalog accepts.
    pub extras: Vec<ExtraDef>,
    /// How the app should use this catalog (derived from `extras`).
    pub role: CatalogRole,
}

impl CatalogDescriptor {
    /// Creates a catalog and derives its role from the extras.
    pub fn new(
        catalog_id: impl Into<String>,
        content_type: ContentType,
        name: impl Into<String>,
        extras: Vec<ExtraDef>,
    ) -> Self {
        let role = CatalogRole::from_extras(&extras);
        Self {
            catalog_id: catalog_id.into(),
            content_type,
            name: name.into(),
            extras,
            role,
        }
    }
}

/// What kind of source a provider is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum ProviderKind {
    /// A Stremio-compatible addon.
    StremioAddon,
    /// Files on the local disk.
    LocalFiles,
    /// Any other kind of source.
    Other(String),
}

/// Yes/no properties of a provider.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderFlags {
    /// The user marked it as local (loopback or LAN), so it gets relaxed network rules.
    pub is_local: bool,
    /// The addon declares adult content.
    pub adult: bool,
    /// The addon has a configuration page.
    pub configurable: bool,
    /// The addon cannot work until it is configured.
    pub configuration_required: bool,
    /// The user allows sending the video file hash to this provider (privacy).
    pub send_video_hash: bool,
}

/// Full description of a provider: identity, capabilities and catalogs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderDescriptor {
    /// Unique id of the provider.
    pub id: ProviderId,
    /// Human-readable name.
    pub name: String,
    /// Version as reported by the provider.
    pub version: String,
    /// Short description from the provider (decision 044).
    #[serde(default)]
    pub description: Option<String>,
    /// Logo image (http/https). Loaded through the engine like posters.
    #[serde(default)]
    pub logo: Option<Url>,
    /// What kind of source this is.
    pub kind: ProviderKind,
    /// Resources the provider can serve.
    pub capabilities: Vec<Capability>,
    /// Catalogs the provider offers.
    pub catalogs: Vec<CatalogDescriptor>,
    /// Yes/no properties.
    pub flags: ProviderFlags,
}

impl ProviderDescriptor {
    /// Catalogs that can be used for search.
    pub fn searchable_catalogs(&self) -> impl Iterator<Item = &CatalogDescriptor> {
        self.catalogs
            .iter()
            .filter(|c| matches!(c.role, CatalogRole::Searchable | CatalogRole::SearchOnly))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_descriptor_saved_before_description_and_logo_still_loads() {
        let json = r#"{"id":"stremio:a","name":"A","version":"1","kind":"StremioAddon",
            "capabilities":[],"catalogs":[],
            "flags":{"is_local":false,"adult":false,"configurable":false,
                     "configuration_required":false,"send_video_hash":false}}"#;
        let d: ProviderDescriptor = serde_json::from_str(json).expect("parses");
        assert_eq!((d.description, d.logo), (None, None));
    }
}
