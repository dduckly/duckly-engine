//! Stremio addon adapter. Wire types live here and never leave this crate's
//! normalization step (anti-corruption layer).

mod dates;
mod manifest;
mod meta;
mod normalize;
mod responses;
mod streams;
mod urls;

pub use dates::parse_iso8601;
pub use manifest::{
    BehaviorHints, CatalogEntry, ExtraEntry, Manifest, ManifestError, ResourceEntry,
    ResourceObject, parse_manifest,
};
pub use meta::parse_meta;
pub use normalize::to_descriptor;
pub use responses::{ResponseError, parse_catalog};
pub use streams::parse_streams;
pub use urls::{BuildError, base_url, catalog_url, encode_extras, meta_url, stream_url};
