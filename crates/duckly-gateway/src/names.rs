//! File names in gateway URLs and the content types derived from them.

/// Content type for a video file name; `application/octet-stream` when unknown.
pub(crate) fn content_type(filename: &str) -> &'static str {
    let extension = filename
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase());
    match extension.as_deref() {
        Some("mkv") => "video/x-matroska",
        Some("mp4" | "m4v") => "video/mp4",
        Some("webm") => "video/webm",
        Some("avi") => "video/x-msvideo",
        Some("ts") => "video/mp2t",
        Some("mov") => "video/quicktime",
        _ => "application/octet-stream",
    }
}

const MAX_NAME: usize = 120;

/// A safe last path segment: the base name only, with characters outside
/// `[A-Za-z0-9._ -]` replaced by `_`. The name is cosmetic (players use it to guess the
/// format), so it never needs to round-trip.
pub(crate) fn safe_filename(name: Option<&str>) -> String {
    let base = name
        .unwrap_or_default()
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default();
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ' ') {
                c
            } else {
                '_'
            }
        })
        .take(MAX_NAME)
        .collect();
    let cleaned = cleaned.trim().trim_start_matches('.').to_string();
    if cleaned.is_empty() {
        "stream".to_string()
    } else {
        cleaned
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_types_follow_the_extension() {
        assert_eq!(content_type("Film.2024.MKV"), "video/x-matroska");
        assert_eq!(content_type("a.mp4"), "video/mp4");
        assert_eq!(content_type("a.m4v"), "video/mp4");
        assert_eq!(content_type("clip.webm"), "video/webm");
        assert_eq!(content_type("noextension"), "application/octet-stream");
        assert_eq!(content_type("archive.rar"), "application/octet-stream");
    }

    #[test]
    fn names_are_reduced_to_a_harmless_base_name() {
        assert_eq!(
            safe_filename(Some("Show/S01/E01 (1080p).mkv")),
            "E01 _1080p_.mkv"
        );
        assert_eq!(safe_filename(Some("..\\..\\x.mp4")), "x.mp4");
        assert_eq!(safe_filename(Some("../")), "stream");
        assert_eq!(safe_filename(Some(".hidden.mkv")), "hidden.mkv");
        assert_eq!(safe_filename(Some("Филм.mkv")), "____.mkv");
        assert_eq!(safe_filename(None), "stream");
        assert_eq!(safe_filename(Some(&"a".repeat(500))).len(), MAX_NAME);
    }
}
