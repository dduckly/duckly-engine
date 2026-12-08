//! Stream ranking (Strategy: a list of `Scorer`s), de-duplication and the unsupported split.

use std::cmp::Reverse;
use std::collections::BTreeSet;

use duckly_model::{
    Codec, ProviderId, Resolution, StreamAttrs, StreamCandidate, StreamId, StreamSource,
};
use duckly_protocol::{RankedStream, ScoreReason};

use super::{AttributeParser, unsupported_of};
use crate::Config;

/// What scorers may look at besides the stream itself.
pub struct RankCtx<'a> {
    /// Preferences.
    pub cfg: &'a Config,
    /// Priority of the stream's provider (0 is first).
    pub provider_position: u32,
    /// Binge group of the stream that played last (continuity bonus).
    pub binge_group: Option<&'a str>,
    /// Streams that played before (memory bonus).
    pub remembered: &'a BTreeSet<StreamId>,
}

/// One scoring rule. Returns `None` when it has nothing to say.
pub trait Scorer: Send + Sync {
    /// Points and the reason for them.
    fn score(&self, stream: &StreamCandidate, ctx: &RankCtx<'_>) -> Option<ScoreReason>;
}

fn reason(label: impl Into<String>, points: i32) -> Option<ScoreReason> {
    Some(ScoreReason {
        label: label.into(),
        points,
    })
}

struct ResolutionScorer;
impl Scorer for ResolutionScorer {
    fn score(&self, s: &StreamCandidate, _: &RankCtx<'_>) -> Option<ScoreReason> {
        match s.attrs.resolution? {
            Resolution::P2160 => reason("resolution 2160p", 40),
            Resolution::P1080 => reason("resolution 1080p", 30),
            Resolution::P720 => reason("resolution 720p", 15),
            Resolution::P480 => reason("resolution 480p", 5),
            _ => None,
        }
    }
}

/// The user's preferred quality beats every other rule (decision 045).
struct QualityScorer;
impl Scorer for QualityScorer {
    fn score(&self, s: &StreamCandidate, ctx: &RankCtx<'_>) -> Option<ScoreReason> {
        let wanted = ctx.cfg.preferred_quality?;
        (s.attrs.resolution? == wanted).then(|| ScoreReason {
            label: format!("preferred quality {}", label_of(wanted)),
            points: 1000,
        })
    }
}

fn label_of(r: Resolution) -> &'static str {
    match r {
        Resolution::P480 => "480p",
        Resolution::P720 => "720p",
        Resolution::P1080 => "1080p",
        Resolution::P2160 => "2160p",
        _ => "other",
    }
}

struct CodecScorer;
impl Scorer for CodecScorer {
    fn score(&self, s: &StreamCandidate, ctx: &RankCtx<'_>) -> Option<ScoreReason> {
        let preferred: Codec = ctx.cfg.preferred_codec?;
        (s.attrs.codec? == preferred).then(|| ScoreReason {
            label: format!("preferred codec {preferred:?}"),
            points: 10,
        })
    }
}

struct SizeScorer;
impl Scorer for SizeScorer {
    fn score(&self, s: &StreamCandidate, ctx: &RankCtx<'_>) -> Option<ScoreReason> {
        let max = ctx.cfg.max_size?;
        (s.attrs.size_bytes? > max).then(|| ScoreReason {
            label: "larger than the size limit".to_string(),
            points: -50,
        })
    }
}

/// Torrents only: a stream nobody shares cannot play, a few seeders play slowly.
struct SeedersScorer;
impl Scorer for SeedersScorer {
    fn score(&self, s: &StreamCandidate, _: &RankCtx<'_>) -> Option<ScoreReason> {
        if !matches!(s.source, StreamSource::Torrent { .. }) {
            return None;
        }
        match s.attrs.seeders? {
            0 => reason("no seeders", -100),
            n @ 1..=4 => reason(format!("few seeders ({n})"), -30),
            5..=49 => None,
            n @ 50..=499 => reason(format!("well seeded ({n})"), 10),
            n => reason(format!("very well seeded ({n})"), 15),
        }
    }
}

struct AudioScorer;
impl Scorer for AudioScorer {
    fn score(&self, s: &StreamCandidate, ctx: &RankCtx<'_>) -> Option<ScoreReason> {
        let lang = ctx
            .cfg
            .preferred_langs
            .iter()
            .find(|l| s.attrs.audio_langs.contains(l))?;
        reason(format!("audio in {}", lang.as_str()), 20)
    }
}

struct ContinuityScorer;
impl Scorer for ContinuityScorer {
    fn score(&self, s: &StreamCandidate, ctx: &RankCtx<'_>) -> Option<ScoreReason> {
        let group = s.hints.binge_group.as_deref()?;
        (Some(group) == ctx.binge_group).then(|| ScoreReason {
            label: "same kind as the last episode".to_string(),
            points: 25,
        })
    }
}

struct MemoryScorer;
impl Scorer for MemoryScorer {
    fn score(&self, s: &StreamCandidate, ctx: &RankCtx<'_>) -> Option<ScoreReason> {
        ctx.remembered.contains(&s.id).then(|| ScoreReason {
            label: "played before".to_string(),
            points: 10,
        })
    }
}

struct ProviderScorer;
impl Scorer for ProviderScorer {
    fn score(&self, _: &StreamCandidate, ctx: &RankCtx<'_>) -> Option<ScoreReason> {
        let points = 3_i32.saturating_sub(i32::try_from(ctx.provider_position).unwrap_or(3));
        (points > 0).then(|| ScoreReason {
            label: format!(
                "provider priority {}",
                ctx.provider_position.saturating_add(1)
            ),
            points,
        })
    }
}

/// The default scorers, in order.
pub fn default_scorers() -> Vec<Box<dyn Scorer>> {
    vec![
        Box::new(QualityScorer),
        Box::new(ResolutionScorer),
        Box::new(CodecScorer),
        Box::new(SizeScorer),
        Box::new(SeedersScorer),
        Box::new(AudioScorer),
        Box::new(ContinuityScorer),
        Box::new(MemoryScorer),
        Box::new(ProviderScorer),
    ]
}

/// Two streams are the same when the full URL (tokens included) or the torrent file matches.
fn dedupe_key(s: &StreamCandidate) -> String {
    match &s.source {
        StreamSource::Url { url } | StreamSource::External { url } => url.as_str().to_string(),
        StreamSource::Torrent {
            info_hash,
            file_idx,
            ..
        } => format!("torrent:{}:{file_idx:?}", info_hash.to_lowercase()),
        StreamSource::YouTube { video_id } => format!("youtube:{video_id}"),
        _ => format!("id:{}", s.id),
    }
}

fn fill_attrs(s: &StreamCandidate, parser: &dyn AttributeParser) -> StreamAttrs {
    let mut attrs = parser.parse(
        s.raw_name.as_deref().unwrap_or(""),
        s.raw_title.as_deref().unwrap_or(""),
    );
    if attrs.size_bytes.is_none() {
        attrs.size_bytes = s.hints.video_size;
    }
    attrs
}

/// Ranks streams. Returns `(playable, unsupported)`, each best first.
pub fn rank_streams(
    candidates: &[StreamCandidate],
    parser: &dyn AttributeParser,
    scorers: &[Box<dyn Scorer>],
    cfg: &Config,
    position: impl Fn(&ProviderId) -> u32,
    binge_group: Option<&str>,
    remembered: &BTreeSet<StreamId>,
) -> (Vec<RankedStream>, Vec<RankedStream>) {
    let mut ranked: Vec<RankedStream> = candidates
        .iter()
        .map(|c| {
            let mut stream = c.clone();
            stream.attrs = fill_attrs(c, parser);
            let ctx = RankCtx {
                cfg,
                provider_position: position(&stream.provider),
                binge_group,
                remembered,
            };
            let mut reasons: Vec<ScoreReason> = scorers
                .iter()
                .filter_map(|s| s.score(&stream, &ctx))
                .collect();
            if reasons.is_empty() {
                // An unexplained order is a bug: say why there are no points.
                reasons.push(ScoreReason {
                    label: "no known attributes".to_string(),
                    points: 0,
                });
            }
            let score = reasons.iter().map(|r| r.points).sum();
            let unsupported = unsupported_of(&stream.source, &cfg.resolvable);
            let can_keep =
                unsupported.is_none() && matches!(stream.source, StreamSource::Torrent { .. });
            RankedStream {
                unsupported,
                can_keep,
                stream,
                score,
                reasons,
                also_from: Vec::new(),
            }
        })
        .collect();
    ranked.sort_by_key(|r| {
        (
            Reverse(r.score),
            position(&r.stream.provider),
            r.stream.id.clone(),
        )
    });

    // Keep the best of each duplicate group; the others become `also_from`.
    let mut kept: Vec<(String, RankedStream)> = Vec::new();
    for r in ranked {
        let key = dedupe_key(&r.stream);
        match kept.iter_mut().find(|(k, _)| *k == key) {
            Some((_, best)) => {
                let provider = r.stream.provider;
                if best.stream.provider != provider && !best.also_from.contains(&provider) {
                    best.also_from.push(provider);
                }
            }
            None => kept.push((key, r)),
        }
    }
    kept.into_iter()
        .map(|(_, r)| r)
        .partition(|r| r.unsupported.is_none() || !cfg.hide_unsupported)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rank::DefaultAttributeParser;
    use duckly_model::{StreamHints, Url};

    fn stream(provider: &str, id: &str, url: &str, name: &str) -> StreamCandidate {
        StreamCandidate {
            id: StreamId::new(id),
            provider: ProviderId::new(provider),
            source: match Url::parse(url) {
                Ok(url) => StreamSource::Url { url },
                Err(_) => StreamSource::Torrent {
                    info_hash: url.to_string(),
                    file_idx: None,
                    sources: Vec::new(),
                },
            },
            raw_name: Some(name.to_string()),
            raw_title: None,
            attrs: StreamAttrs::default(),
            hints: StreamHints::default(),
            embedded_subtitles: Vec::new(),
        }
    }

    fn rank(list: &[StreamCandidate], cfg: &Config) -> (Vec<RankedStream>, Vec<RankedStream>) {
        let pos = |p: &ProviderId| if p.as_str() == "a" { 0 } else { 1 };
        let scorers = default_scorers();
        rank_streams(
            list,
            &DefaultAttributeParser,
            &scorers,
            cfg,
            pos,
            None,
            &BTreeSet::new(),
        )
    }

    #[test]
    fn higher_resolution_wins_with_reasons() {
        let list = [
            stream("b", "s1", "https://x.invalid/1", "720p"),
            stream("b", "s2", "https://x.invalid/2", "1080p"),
        ];
        let (items, _) = rank(&list, &Config::default());
        let first = items
            .first()
            .map(|r| (r.stream.id.as_str().to_string(), r.score));
        assert_eq!(first, Some(("s2".to_string(), 32)));
        assert!(items.iter().all(|r| !r.reasons.is_empty()));
    }

    #[test]
    fn same_url_is_merged_and_torrent_is_unsupported() {
        let list = [
            stream("a", "s1", "https://x.invalid/same", "1080p"),
            stream("b", "s2", "https://x.invalid/same", "1080p"),
            stream("b", "s3", "0123abcd", "2160p torrent"),
        ];
        let (items, hidden) = rank(&list, &Config::default());
        assert_eq!(items.len(), 1);
        assert_eq!(
            items.first().map(|r| r.also_from.clone()),
            Some(vec![ProviderId::new("b")])
        );
        assert_eq!(hidden.len(), 1);
        assert!(hidden.iter().all(|r| r.unsupported.is_some()));
    }

    #[test]
    fn size_limit_and_preferences() {
        let cfg = Config {
            max_size: Some(1024 * 1024 * 1024),
            preferred_codec: Some(Codec::Hevc),
            ..Config::default()
        };
        let list = [
            stream("b", "big", "https://x.invalid/1", "1080p x264 5 GB English"),
            stream("b", "small", "https://x.invalid/2", "1080p HEVC 900 MB"),
        ];
        let (items, _) = rank(&list, &cfg);
        let order: Vec<&str> = items.iter().map(|r| r.stream.id.as_str()).collect();
        assert_eq!(order, ["small", "big"]);
    }

    #[test]
    fn torrents_without_seeders_sink_and_well_seeded_ones_rise() {
        let mut cfg = Config::default();
        cfg.resolvable.insert("torrent".to_string());
        let list = [
            stream("b", "dead", "hash-dead", "1080p 👤 0"),
            stream("b", "busy", "hash-busy", "720p 👤 300"),
            stream("b", "web", "https://x.invalid/1", "720p 👤 300"),
        ];
        let (items, unsupported) = rank(&list, &cfg);
        assert!(unsupported.is_empty());
        let order: Vec<&str> = items.iter().map(|r| r.stream.id.as_str()).collect();
        assert_eq!(order, ["busy", "web", "dead"]);
        let labels = |id: &str| {
            items
                .iter()
                .find(|r| r.stream.id.as_str() == id)
                .map(|r| {
                    r.reasons
                        .iter()
                        .map(|x| x.label.clone())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        };
        assert!(labels("dead").contains(&"no seeders".to_string()));
        assert!(labels("busy").contains(&"well seeded (300)".to_string()));
        assert!(
            !labels("web").iter().any(|l| l.contains("seed")),
            "only torrents"
        );
    }
}
