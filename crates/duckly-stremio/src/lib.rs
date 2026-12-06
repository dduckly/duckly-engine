//! Stremio addon adapter. Wire types live here and never leave this crate's
//! normalization step (anti-corruption layer).

mod manifest;
mod normalize;
mod urls;

pub use manifest::{
    BehaviorHints, CatalogEntry, ExtraEntry, Manifest, ManifestError, ResourceEntry,
    ResourceObject, parse_manifest,
};
pub use normalize::to_descriptor;
pub use urls::{BuildError, base_url, catalog_url, encode_extras, meta_url, stream_url};
