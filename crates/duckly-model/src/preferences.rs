//! What a user prefers, as far as the engine acts on it (decision 045).

use serde::{Deserialize, Serialize};

use crate::{LangTag, Resolution};

/// Most languages kept per list.
pub const MAX_LANGS: usize = 5;

/// The user's preferences that change what the engine does. Presentation and device
/// settings (theme, player, subtitle size, ...) stay in the client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    /// Audio languages, best first; ranks streams.
    pub audio_langs: Vec<LangTag>,
    /// Subtitle languages: the preferred one first, then fallbacks; ranks subtitles.
    pub subtitle_langs: Vec<LangTag>,
    /// Streams at this resolution are listed first; `None` is Auto.
    pub quality: Option<Resolution>,
}

impl Default for Preferences {
    /// English audio and subtitles, quality Auto.
    fn default() -> Self {
        Self {
            audio_langs: vec![LangTag::new("en")],
            subtitle_langs: vec![LangTag::new("en")],
            quality: None,
        }
    }
}

impl Preferences {
    /// Empty tags and repeats dropped, at most [`MAX_LANGS`] per list.
    #[must_use]
    pub fn normalized(mut self) -> Self {
        self.audio_langs = clean(self.audio_langs);
        self.subtitle_langs = clean(self.subtitle_langs);
        self
    }
}

fn clean(langs: Vec<LangTag>) -> Vec<LangTag> {
    let mut out: Vec<LangTag> = Vec::new();
    for lang in langs {
        let lang = LangTag::new(lang.as_str());
        if !lang.as_str().is_empty() && !out.contains(&lang) && out.len() < MAX_LANGS {
            out.push(lang);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(list: &[&str]) -> Vec<LangTag> {
        list.iter().map(LangTag::new).collect()
    }

    #[test]
    fn languages_are_cleaned_up() {
        let p = Preferences {
            audio_langs: tags(&["EN", " en ", "", "sr", "de", "fr", "it", "es"]),
            subtitle_langs: tags(&["sr", "sr"]),
            quality: None,
        }
        .normalized();
        assert_eq!(p.audio_langs, tags(&["en", "sr", "de", "fr", "it"]));
        assert_eq!(p.subtitle_langs, tags(&["sr"]));
    }

    #[test]
    fn missing_fields_take_the_defaults() {
        let p: Preferences = serde_json::from_str(r#"{"quality":"p1080"}"#).expect("parses");
        assert_eq!(p.quality, Some(Resolution::P1080));
        assert_eq!(p.subtitle_langs, tags(&["en"]));
        let p: Preferences = serde_json::from_str("{}").expect("parses");
        assert_eq!(p, Preferences::default());
    }
}
