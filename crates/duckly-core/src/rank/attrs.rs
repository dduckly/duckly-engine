//! Guessing stream attributes from free text (Strategy: `AttributeParser`).
//! Heuristic by nature: raw strings are always kept next to the result.

use duckly_model::{Codec, Hdr, LangTag, Resolution, SourceKind, StreamAttrs};

/// Extracts attributes from a stream's name and title.
pub trait AttributeParser: Send + Sync {
    /// Parses `name` and `title` together.
    fn parse(&self, name: &str, title: &str) -> StreamAttrs;
}

/// Token-based parser (no regex crate in the core).
#[derive(Debug, Clone, Copy, Default)]
pub struct DefaultAttributeParser;

/// Lowercase words; everything except letters, digits, `+` and `.` separates them.
fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || c == '+' || c == '.'))
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

/// Same, but `.` also separates (for `h.265`, `Film.1080p.mkv`).
fn tokens(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || c == '+'))
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

fn has(tokens: &[String], any: &[&str]) -> bool {
    tokens.iter().any(|t| any.contains(&t.as_str()))
}

fn has_pair(tokens: &[String], first: &str, second: &str) -> bool {
    tokens
        .windows(2)
        .any(|w| matches!(w, [a, b] if a == first && b == second))
}

fn resolution(t: &[String]) -> Option<Resolution> {
    if has(t, &["2160p", "4k", "uhd"]) {
        Some(Resolution::P2160)
    } else if has(t, &["1080p", "1080i", "fhd"]) {
        Some(Resolution::P1080)
    } else if has(t, &["720p", "hd720"]) {
        Some(Resolution::P720)
    } else if has(t, &["480p", "sd"]) {
        Some(Resolution::P480)
    } else {
        None
    }
}

fn codec(t: &[String]) -> Option<Codec> {
    if has(t, &["hevc", "x265", "h265"]) || has_pair(t, "h", "265") {
        Some(Codec::Hevc)
    } else if has(t, &["x264", "h264", "avc"]) || has_pair(t, "h", "264") {
        Some(Codec::H264)
    } else if has(t, &["av1"]) {
        Some(Codec::Av1)
    } else {
        None
    }
}

fn hdr(t: &[String]) -> Option<Hdr> {
    if has(t, &["dv", "dovi", "dolbyvision"]) || has_pair(t, "dolby", "vision") {
        Some(Hdr::DolbyVision)
    } else if has(t, &["hdr10+", "hdr10plus"]) {
        Some(Hdr::Hdr10Plus)
    } else if has(t, &["hdr10", "hdr"]) {
        Some(Hdr::Hdr10)
    } else {
        None
    }
}

fn source_kind(t: &[String]) -> Option<SourceKind> {
    if has(t, &["webdl"]) || has_pair(t, "web", "dl") {
        Some(SourceKind::WebDl)
    } else if has(t, &["webrip"]) || has_pair(t, "web", "rip") {
        Some(SourceKind::WebRip)
    } else if has(t, &["bdrip", "brrip"]) {
        Some(SourceKind::BdRip)
    } else if has(t, &["bluray", "remux"]) || has_pair(t, "blu", "ray") {
        Some(SourceKind::BluRay)
    } else if has(t, &["hdtv"]) {
        Some(SourceKind::Hdtv)
    } else if has(t, &["cam", "hdcam", "camrip", "telesync"]) {
        Some(SourceKind::Cam)
    } else {
        None
    }
}

fn unit_factor(unit: &str) -> Option<f64> {
    match unit {
        "gb" | "gib" => Some(1024.0 * 1024.0 * 1024.0),
        "mb" | "mib" => Some(1024.0 * 1024.0),
        _ => None,
    }
}

fn to_bytes(number: &str, unit: &str) -> Option<u64> {
    let value: f64 = number.parse().ok()?;
    let factor = unit_factor(unit)?;
    let bytes = value * factor;
    // `as` saturates for floats; non-finite or negative values are rejected first.
    (bytes.is_finite() && bytes > 0.0).then_some(bytes as u64)
}

/// `2.1 GB`, `2.1GB`, `700 MB`.
fn size(text: &str) -> Option<u64> {
    let w = words(text);
    for (i, word) in w.iter().enumerate() {
        if let Some(next) = w.get(i + 1) {
            if let Some(bytes) = to_bytes(word, next) {
                return Some(bytes);
            }
        }
        let split = word.find(|c: char| c.is_ascii_alphabetic());
        if let Some((number, unit)) = split.and_then(|at| Some((word.get(..at)?, word.get(at..)?)))
        {
            if let Some(bytes) = to_bytes(number, unit) {
                return Some(bytes);
            }
        }
    }
    None
}

const LANG_WORDS: [(&str, &str); 14] = [
    ("english", "en"),
    ("eng", "en"),
    ("serbian", "sr"),
    ("srp", "sr"),
    ("croatian", "hr"),
    ("french", "fr"),
    ("german", "de"),
    ("spanish", "es"),
    ("italian", "it"),
    ("ita", "it"),
    ("russian", "ru"),
    ("portuguese", "pt"),
    ("japanese", "ja"),
    ("multi", "mul"),
];

const LANG_FLAGS: [(&str, &str); 10] = [
    ("🇬🇧", "en"),
    ("🇺🇸", "en"),
    ("🇷🇸", "sr"),
    ("🇭🇷", "hr"),
    ("🇫🇷", "fr"),
    ("🇩🇪", "de"),
    ("🇪🇸", "es"),
    ("🇮🇹", "it"),
    ("🇷🇺", "ru"),
    ("🇯🇵", "ja"),
];

fn audio_langs(text: &str, t: &[String]) -> Vec<LangTag> {
    let mut out: Vec<LangTag> = Vec::new();
    let mut add = |code: &str| {
        let tag = LangTag::new(code);
        if !out.contains(&tag) {
            out.push(tag);
        }
    };
    for (word, code) in LANG_WORDS {
        if has(t, &[word]) {
            add(code);
        }
    }
    for (flag, code) in LANG_FLAGS {
        if text.contains(flag) {
            add(code);
        }
    }
    out
}

/// Seeders as torrent addons write them: `👤 123`, `Seeders: 123`, `seeds 12`.
fn seeders(text: &str) -> Option<u32> {
    let number_after = |rest: &str| {
        let rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == ':');
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        digits.parse::<u32>().ok()
    };
    if let Some(at) = text.find('👤') {
        let rest = text.get(at + '👤'.len_utf8()..).unwrap_or_default();
        if let Some(n) = number_after(rest) {
            return Some(n);
        }
    }
    let lower = text.to_lowercase();
    ["seeders", "seeds"].iter().find_map(|word| {
        let at = lower.find(word)?;
        number_after(lower.get(at + word.len()..).unwrap_or_default())
    })
}

impl AttributeParser for DefaultAttributeParser {
    fn parse(&self, name: &str, title: &str) -> StreamAttrs {
        let text = format!("{name}\n{title}");
        let t = tokens(&text);
        let attrs = StreamAttrs {
            resolution: resolution(&t),
            codec: codec(&t),
            hdr: hdr(&t),
            source_kind: source_kind(&t),
            size_bytes: size(&text),
            audio_langs: audio_langs(&text, &t),
            seeders: seeders(&text),
            confidence: 0.0,
        };
        let found = [
            attrs.resolution.is_some(),
            attrs.codec.is_some(),
            attrs.hdr.is_some(),
            attrs.source_kind.is_some(),
            attrs.size_bytes.is_some(),
        ]
        .iter()
        .filter(|found| **found)
        .count();
        // At most 5, so the conversion is exact.
        let found = u8::try_from(found).unwrap_or(5);
        StreamAttrs {
            confidence: f32::from(found) / 5.0,
            ..attrs
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1024 * 1024 * 1024;
    const MB: u64 = 1024 * 1024;

    fn p(name: &str, title: &str) -> StreamAttrs {
        DefaultAttributeParser.parse(name, title)
    }

    #[test]
    fn resolutions() {
        let cases = [
            ("Addon 4K", Some(Resolution::P2160)),
            ("Film.2160p.mkv", Some(Resolution::P2160)),
            ("UHD remux", Some(Resolution::P2160)),
            ("1080p", Some(Resolution::P1080)),
            ("Film.1999.1080p.BluRay", Some(Resolution::P1080)),
            ("720p WEB", Some(Resolution::P720)),
            ("480p", Some(Resolution::P480)),
            ("no quality here", None),
            ("10800p is not a resolution", None),
        ];
        for (text, want) in cases {
            assert_eq!(p(text, "").resolution, want, "{text}");
        }
    }

    #[test]
    fn codecs() {
        let cases = [
            ("x265", Some(Codec::Hevc)),
            ("HEVC 10bit", Some(Codec::Hevc)),
            ("H.265", Some(Codec::Hevc)),
            ("h265", Some(Codec::Hevc)),
            ("x264", Some(Codec::H264)),
            ("H.264 AAC", Some(Codec::H264)),
            ("AVC", Some(Codec::H264)),
            ("AV1 opus", Some(Codec::Av1)),
            ("divx", None),
        ];
        for (text, want) in cases {
            assert_eq!(p("", text).codec, want, "{text}");
        }
    }

    #[test]
    fn hdr_and_source() {
        assert_eq!(p("", "Dolby Vision").hdr, Some(Hdr::DolbyVision));
        assert_eq!(p("", "DV HDR").hdr, Some(Hdr::DolbyVision));
        assert_eq!(p("", "HDR10+").hdr, Some(Hdr::Hdr10Plus));
        assert_eq!(p("", "HDR10").hdr, Some(Hdr::Hdr10));
        assert_eq!(p("", "HDR").hdr, Some(Hdr::Hdr10));
        assert_eq!(p("", "SDR").hdr, None);
        assert_eq!(p("", "WEB-DL").source_kind, Some(SourceKind::WebDl));
        assert_eq!(p("", "WEBRip").source_kind, Some(SourceKind::WebRip));
        assert_eq!(p("", "Blu-Ray").source_kind, Some(SourceKind::BluRay));
        assert_eq!(p("", "BDRip").source_kind, Some(SourceKind::BdRip));
        assert_eq!(p("", "HDTV").source_kind, Some(SourceKind::Hdtv));
        assert_eq!(p("", "HDCAM").source_kind, Some(SourceKind::Cam));
        assert_eq!(p("", "webcam footage").source_kind, None);
    }

    #[test]
    fn sizes() {
        assert_eq!(p("", "2 GB").size_bytes, Some(2 * GB));
        assert_eq!(p("", "700MB").size_bytes, Some(700 * MB));
        assert_eq!(p("", "💾 1.5 GiB").size_bytes, Some(GB + GB / 2));
        assert_eq!(p("", "size unknown").size_bytes, None);
        assert_eq!(p("", "1999 film").size_bytes, None);
    }

    #[test]
    fn languages_and_confidence() {
        let a = p("Example", "Multi 🇷🇸 English 1080p x264 WEB-DL 2 GB HDR");
        assert_eq!(
            a.audio_langs,
            vec![LangTag::new("en"), LangTag::new("mul"), LangTag::new("sr")]
        );
        assert!((a.confidence - 1.0).abs() < f32::EPSILON);
        assert!(p("", "").confidence.abs() < f32::EPSILON);
        assert!(p("", "").audio_langs.is_empty());
    }

    #[test]
    fn seeders_are_read_in_the_usual_forms() {
        assert_eq!(
            p("Torrentio\n4k", "Film.2160p 👤 152 💾 20 GB").seeders,
            Some(152)
        );
        assert_eq!(p("x", "👤152").seeders, Some(152));
        assert_eq!(p("x", "Seeders: 7 | 1080p").seeders, Some(7));
        assert_eq!(p("x", "seeds 0").seeders, Some(0));
        assert_eq!(p("x", "Film 1080p 2 GB").seeders, None);
        assert_eq!(p("x", "👤 many").seeders, None);
    }
}
