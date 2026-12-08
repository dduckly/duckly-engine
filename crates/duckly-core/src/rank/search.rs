//! Merging search results across providers: one hit per item, best match first.

use std::cmp::Reverse;
use std::collections::BTreeMap;

use duckly_model::{MediaPreview, ProviderId};
use duckly_protocol::SearchHit;

/// One catalog's search results, in the provider's order.
#[derive(Debug, Clone, Copy)]
pub struct SearchList<'a> {
    /// Catalog id.
    pub catalog_id: &'a str,
    /// Catalog name.
    pub catalog_name: &'a str,
    /// The results.
    pub items: &'a [MediaPreview],
}

impl<'a> SearchList<'a> {
    /// Results from a catalog whose name is its id.
    pub fn unnamed(catalog_id: &'a str, items: &'a [MediaPreview]) -> Self {
        Self {
            catalog_id,
            catalog_name: catalog_id,
            items,
        }
    }
}

/// Same item from different providers: IMDb, TMDB and Kitsu ids are global;
/// any other id is only unique within its provider.
fn canonical_key(preview: &MediaPreview) -> String {
    let id = preview.media.id.as_str();
    let global = id.starts_with("tmdb:")
        || id.starts_with("kitsu:")
        || (id.starts_with("tt") && id.chars().nth(2).is_some_and(|c| c.is_ascii_digit()));
    if global {
        id.to_string()
    } else {
        format!("{}:{id}", preview.provider)
    }
}

/// Lowercase letters and digits, single spaces.
fn normalize(text: &str) -> String {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Edit distance, two rows, no indexing (cannot panic).
fn levenshtein(a: &[char], b: &[char]) -> usize {
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = Vec::with_capacity(b.len().saturating_add(1));
        cur.push(i.saturating_add(1));
        for (j, cb) in b.iter().enumerate() {
            let substitute = prev
                .get(j)
                .copied()
                .unwrap_or(usize::MAX)
                .saturating_add(usize::from(ca != cb));
            let delete = prev
                .get(j + 1)
                .copied()
                .unwrap_or(usize::MAX)
                .saturating_add(1);
            let insert = cur.last().copied().unwrap_or(usize::MAX).saturating_add(1);
            cur.push(substitute.min(delete).min(insert));
        }
        prev = cur;
    }
    prev.last().copied().unwrap_or(0)
}

/// How well a title matches the query: 3 exact, 2 prefix, then similarity in per mille.
fn match_score(title: &str, query: &str) -> (u8, u32) {
    let title = normalize(title);
    let query = normalize(query);
    if title == query {
        return (3, 1000);
    }
    // Prefix on a word boundary: "the matrix reloaded" yes, "the matrixx show" no.
    let word_prefix = title
        .strip_prefix(&query)
        .is_some_and(|rest| rest.starts_with(' '));
    if !query.is_empty() && word_prefix {
        return (2, 1000);
    }
    // Long titles are cut, so the cost stays bounded.
    let a: Vec<char> = title.chars().take(64).collect();
    let b: Vec<char> = query.chars().take(64).collect();
    let longest = a.len().max(b.len()).max(1);
    let distance = levenshtein(&a, &b).min(longest);
    let similarity = (longest - distance).saturating_mul(1000) / longest;
    (
        u8::from(similarity >= 600),
        u32::try_from(similarity).unwrap_or(0),
    )
}

/// Merges and ranks. `results` are per target, each in the provider's own order (providers
/// usually sort by relevance); `position` gives provider priority.
pub fn rank_hits<'a>(
    query: &str,
    results: impl Iterator<Item = SearchList<'a>>,
    position: impl Fn(&ProviderId) -> u32,
) -> Vec<SearchHit> {
    // Remember where each item stood in its provider's list, and which catalog it is from.
    let mut all: Vec<(usize, &MediaPreview, SearchList<'a>)> = results
        .flat_map(|list| {
            list.items
                .iter()
                .enumerate()
                .map(move |(rank, p)| (rank, p, list))
        })
        .collect();
    // Best provider first, so its entry is the one shown for duplicates.
    all.sort_by_key(|(rank, p, _)| (position(&p.provider), p.provider.clone(), *rank));

    let mut merged: BTreeMap<String, (usize, SearchHit)> = BTreeMap::new();
    let mut order: Vec<String> = Vec::new();
    for (rank, preview, list) in all {
        let key = canonical_key(preview);
        match merged.get_mut(&key) {
            Some((best_rank, hit)) => {
                *best_rank = (*best_rank).min(rank);
                if hit.provider != preview.provider && !hit.also_from.contains(&preview.provider) {
                    hit.also_from.push(preview.provider.clone());
                }
            }
            None => {
                order.push(key.clone());
                merged.insert(
                    key,
                    (
                        rank,
                        SearchHit {
                            media: preview.media.clone(),
                            title: preview.title.clone(),
                            poster: preview.poster.clone(),
                            year_text: preview.year_text.clone(),
                            provider: preview.provider.clone(),
                            catalog_id: list.catalog_id.to_string(),
                            catalog_name: list.catalog_name.to_string(),
                            also_from: Vec::new(),
                        },
                    ),
                );
            }
        }
    }

    let mut hits: Vec<(usize, SearchHit)> = order
        .into_iter()
        .filter_map(|k| merged.remove(&k))
        .collect();
    hits.sort_by_key(|(rank, hit)| {
        let (class, similarity) = match_score(&hit.title, query);
        (
            Reverse(class),
            Reverse(similarity),
            position(&hit.provider),
            Reverse(hit.poster.is_some()),
            // Equal so far: keep the provider's own (relevance) order.
            *rank,
            normalize(&hit.title),
        )
    });
    let hits: Vec<SearchHit> = hits.into_iter().map(|(_, hit)| hit).collect();
    hits
}

#[cfg(test)]
mod tests {
    use super::*;
    use duckly_model::{ContentType, MediaRef};

    fn preview(provider: &str, id: &str, title: &str) -> MediaPreview {
        MediaPreview {
            media: MediaRef::new(ContentType::movie(), id),
            title: title.to_string(),
            poster: None,
            poster_shape: None,
            year_text: None,
            provider: ProviderId::new(provider),
        }
    }

    fn pos(p: &ProviderId) -> u32 {
        if p.as_str() == "a" { 0 } else { 1 }
    }

    #[test]
    fn duplicates_merge_into_also_from() {
        let a = vec![preview("a", "tt0000001", "Example Film")];
        let b = vec![
            preview("b", "tt0000001", "Example Film"),
            preview("b", "local-1", "Example Film Two"),
        ];
        let hits = rank_hits(
            "example film",
            [
                SearchList::unnamed("top", &a),
                SearchList {
                    catalog_id: "pop",
                    catalog_name: "Popular",
                    items: &b,
                },
            ]
            .into_iter(),
            pos,
        );
        assert_eq!(hits.len(), 2);
        let first = hits
            .first()
            .map(|h| (h.provider.as_str(), h.also_from.clone()));
        assert_eq!(first, Some(("a", vec![ProviderId::new("b")])));
        let second = hits
            .get(1)
            .map(|h| (h.catalog_id.as_str(), h.catalog_name.as_str()));
        assert_eq!(
            second,
            Some(("pop", "Popular")),
            "each hit names its catalog"
        );
    }

    #[test]
    fn exact_before_prefix_before_fuzzy() {
        let list = vec![
            preview("a", "tt3", "Exampel"),
            preview("a", "tt2", "Example Returns"),
            preview("a", "tt1", "Example"),
            preview("a", "tt4", "Unrelated Thing"),
        ];
        let hits = rank_hits(
            "example",
            std::iter::once(SearchList::unnamed("c", &list)),
            pos,
        );
        let titles: Vec<&str> = hits.iter().map(|h| h.title.as_str()).collect();
        assert_eq!(
            titles,
            ["Example", "Example Returns", "Exampel", "Unrelated Thing"]
        );
    }

    #[test]
    fn equal_matches_keep_the_provider_order() {
        let list = vec![
            preview("a", "tt1", "The Matrix Reloaded"),
            preview("a", "tt2", "The Matrix Defence"),
            preview("a", "tt3", "The Matrix"),
        ];
        let hits = rank_hits(
            "the matrix",
            std::iter::once(SearchList::unnamed("c", &list)),
            pos,
        );
        let titles: Vec<&str> = hits.iter().map(|h| h.title.as_str()).collect();
        assert_eq!(
            titles,
            ["The Matrix", "The Matrix Reloaded", "The Matrix Defence"]
        );
    }

    #[test]
    fn levenshtein_basics() {
        let c = |s: &str| s.chars().collect::<Vec<_>>();
        assert_eq!(levenshtein(&c("kitten"), &c("sitting")), 3);
        assert_eq!(levenshtein(&c(""), &c("abc")), 3);
        assert_eq!(levenshtein(&c("same"), &c("same")), 0);
    }
}
