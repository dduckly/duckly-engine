//! Language normalization: ISO 639-2/B, 639-2/T, 639-1 codes and English names -> ISO 639-1.

use duckly_model::LangTag;

/// (639-1, 639-2/B, 639-2/T, english name). Small on purpose; extend when needed.
const LANGS: &[(&str, &str, &str, &str)] = &[
    ("en", "eng", "eng", "english"),
    ("sr", "srp", "srp", "serbian"),
    ("hr", "hrv", "hrv", "croatian"),
    ("bs", "bos", "bos", "bosnian"),
    ("sl", "slv", "slv", "slovenian"),
    ("mk", "mac", "mkd", "macedonian"),
    ("bg", "bul", "bul", "bulgarian"),
    ("de", "ger", "deu", "german"),
    ("fr", "fre", "fra", "french"),
    ("es", "spa", "spa", "spanish"),
    ("it", "ita", "ita", "italian"),
    ("pt", "por", "por", "portuguese"),
    ("ru", "rus", "rus", "russian"),
    ("pl", "pol", "pol", "polish"),
    ("cs", "cze", "ces", "czech"),
    ("nl", "dut", "nld", "dutch"),
    ("sv", "swe", "swe", "swedish"),
    ("tr", "tur", "tur", "turkish"),
    ("el", "gre", "ell", "greek"),
    ("ro", "rum", "ron", "romanian"),
    ("hu", "hun", "hun", "hungarian"),
    ("ar", "ara", "ara", "arabic"),
    ("ja", "jpn", "jpn", "japanese"),
    ("ko", "kor", "kor", "korean"),
    ("zh", "chi", "zho", "chinese"),
];

/// Maps a raw language string to a `LangTag`.
/// Known languages become their ISO 639-1 code; unknown text is kept (trimmed, lowercased).
pub fn normalize_lang(raw: &str) -> LangTag {
    let lowered = raw.trim().to_lowercase();
    // "pt-BR" and "en_US" -> look up only the primary part.
    let primary = lowered.split(['-', '_']).next().unwrap_or("");

    for (c1, c2b, c2t, name) in LANGS {
        if primary == *c1 || primary == *c2b || primary == *c2t || lowered == *name {
            return LangTag::new(*c1);
        }
    }
    LangTag::new(&lowered)
}
