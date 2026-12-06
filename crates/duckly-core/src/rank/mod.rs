//! Ranking: attribute parsing, stream scoring, search and subtitle merging.

mod attrs;
mod search;
mod streams;
mod subtitles;

pub use attrs::{AttributeParser, DefaultAttributeParser};
pub use search::rank_hits;
pub use streams::{RankCtx, Scorer, default_scorers, rank_streams};
pub use subtitles::rank_subtitles;

use duckly_model::{StreamSource, Unsupported};

/// Why this build cannot play a source, or `None` if it can.
pub fn unsupported_of(source: &StreamSource) -> Option<Unsupported> {
    let kind = match source {
        StreamSource::Url { .. } | StreamSource::External { .. } => return None,
        StreamSource::YouTube { .. } => "youtube",
        StreamSource::Torrent { .. } => "torrent",
        _ => "unknown",
    };
    Some(Unsupported::NeedsResolver {
        kind: kind.to_string(),
    })
}
