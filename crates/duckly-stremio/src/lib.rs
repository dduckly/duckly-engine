//! Stremio addon adapter. Wire types live here and never leave this crate's
//! normalization step (anti-corruption layer).

mod dates;
mod factory;
mod lang;
mod manifest;
mod meta;
mod normalize;
mod provider;
mod responses;
mod streams;
mod subtitles;
mod urls;

pub use dates::parse_iso8601;
pub use factory::{StremioFactory, provider_id};
pub use lang::normalize_lang;
pub use manifest::{
    BehaviorHints, CatalogEntry, ExtraEntry, Manifest, ManifestError, ResourceEntry,
    ResourceObject, parse_manifest,
};
pub use meta::parse_meta;
pub use normalize::to_descriptor;
pub use provider::StremioProvider;
pub use responses::{ResponseError, parse_catalog};
pub use streams::parse_streams;
pub use subtitles::parse_subtitles;
pub use urls::{
    BuildError, base_url, catalog_url, encode_extras, meta_url, stream_url, subtitles_url,
};
