//! Catalog requests and results: extras, previews and pages.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use url::Url;

use crate::{MediaRef, ProviderId};

/// Optional parameters of a catalog request.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Extras {
    /// Free-text search query.
    pub search: Option<String>,
    /// Genre filter.
    pub genre: Option<String>,
    /// Number of items to skip (pagination offset).
    pub skip: Option<u32>,
    /// Any other extra declared by the catalog. Sorted, so URLs stay stable.
    pub other: BTreeMap<String, String>,
}

/// Shape of a poster image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PosterShape {
    /// Portrait, like a movie poster.
    Poster,
    /// Square, like an album cover.
    Square,
    /// Wide, like a TV still.
    Landscape,
}

/// One entry in a catalog list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaPreview {
    /// The item this preview stands for.
    pub media: MediaRef,
    /// Display title.
    pub title: String,
    /// Poster image, if any.
    pub poster: Option<Url>,
    /// Shape of the poster.
    pub poster_shape: Option<PosterShape>,
    /// Free text such as `"1999"` or `"2010-2015"`; never parsed.
    pub year_text: Option<String>,
    /// Which provider returned it.
    pub provider: ProviderId,
}

/// One page of results.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Page<T> {
    /// Items on this page.
    pub items: Vec<T>,
    /// Offset to ask for next, or `None` when the list has ended.
    pub next_skip: Option<u32>,
}

impl<T> Page<T> {
    /// Builds a page requested at offset `skip`.
    /// An empty page means the end of the list.
    pub fn from_items(items: Vec<T>, skip: u32) -> Self {
        let next_skip = if items.is_empty() {
            None
        } else {
            let count = u32::try_from(items.len()).unwrap_or(u32::MAX);
            Some(skip.saturating_add(count))
        };
        Self { items, next_skip }
    }
}
