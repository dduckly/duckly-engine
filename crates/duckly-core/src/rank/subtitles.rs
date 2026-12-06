//! Subtitle merging: preferred language first, then origin, one entry per URL.

use duckly_model::{LangTag, SubOrigin, SubtitleCandidate};

fn origin_rank(origin: SubOrigin) -> u8 {
    match origin {
        SubOrigin::EmbeddedInStream => 0,
        SubOrigin::Sidecar => 1,
        SubOrigin::Container => 2,
        SubOrigin::Provider => 3,
        _ => 4,
    }
}

/// Ranks and de-duplicates by URL.
pub fn rank_subtitles(
    items: impl Iterator<Item = SubtitleCandidate>,
    preferred: &[LangTag],
) -> Vec<SubtitleCandidate> {
    let mut list: Vec<SubtitleCandidate> = items.collect();
    let lang_rank = |l: &LangTag| {
        preferred
            .iter()
            .position(|p| p == l)
            .unwrap_or(preferred.len())
    };
    list.sort_by(|a, b| {
        (lang_rank(&a.lang), origin_rank(a.origin), a.url.as_str()).cmp(&(
            lang_rank(&b.lang),
            origin_rank(b.origin),
            b.url.as_str(),
        ))
    });
    let mut out: Vec<SubtitleCandidate> = Vec::new();
    for item in list {
        if !out.iter().any(|o| o.url == item.url) {
            out.push(item);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use duckly_model::Url;

    fn sub(url: &str, lang: &str, origin: SubOrigin) -> Option<SubtitleCandidate> {
        Some(SubtitleCandidate {
            url: Url::parse(url).ok()?,
            lang: LangTag::new(lang),
            origin,
            provider: None,
        })
    }

    #[test]
    fn language_then_origin_then_dedupe() {
        let items = [
            sub(
                "https://s.invalid/fr.srt",
                "fr",
                SubOrigin::EmbeddedInStream,
            ),
            sub("https://s.invalid/en-p.srt", "en", SubOrigin::Provider),
            sub(
                "https://s.invalid/en-e.srt",
                "en",
                SubOrigin::EmbeddedInStream,
            ),
            sub("https://s.invalid/en-p.srt", "en", SubOrigin::Provider),
        ];
        let out = rank_subtitles(items.into_iter().flatten(), &[LangTag::new("en")]);
        let urls: Vec<&str> = out.iter().map(|s| s.url.path()).collect();
        assert_eq!(urls, ["/en-e.srt", "/en-p.srt", "/fr.srt"]);
    }
}
