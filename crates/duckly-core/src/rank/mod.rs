//! Ranking: attribute parsing, stream scoring, search and subtitle merging.

mod attrs;
mod search;
mod streams;
mod subtitles;

pub use attrs::{AttributeParser, DefaultAttributeParser};
pub use search::{SearchList, rank_hits};
pub use streams::{RankCtx, Scorer, default_scorers, rank_streams};
pub use subtitles::rank_subtitles;

use std::collections::BTreeSet;

use duckly_model::{StreamSource, Unsupported};

/// Why this build cannot play a source, or `None` if it can. Plain and external URLs are
/// always playable; other kinds only when a resolver registered them (`resolvable`).
pub fn unsupported_of(source: &StreamSource, resolvable: &BTreeSet<String>) -> Option<Unsupported> {
    if matches!(
        source,
        StreamSource::Url { .. } | StreamSource::External { .. }
    ) {
        return None;
    }
    let kind = source.label();
    if resolvable.contains(kind) {
        return None;
    }
    Some(Unsupported::NeedsResolver {
        kind: kind.to_string(),
    })
}
