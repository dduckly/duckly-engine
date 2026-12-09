//! What each download was played as, stored next to the data so it survives a restart
//! (decision 049). One line per torrent:
//! `<info hash>\t<file index>\t<content type>\t<video id>\t<title>`.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use duckly_model::{ContentType, VideoRef};

/// The file of a torrent last played, and as what.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownEntry {
    /// Index of the file inside the torrent.
    pub file: usize,
    /// The video it was played as.
    pub video: Option<VideoRef>,
    /// What the user played.
    pub title: Option<String>,
}

/// Known downloads by info hash.
pub type Known = BTreeMap<String, KnownEntry>;

const FILE: &str = "downloads.tsv";

fn clean(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_string()
}

fn some(text: &str) -> Option<String> {
    let text = clean(text);
    (!text.is_empty()).then_some(text)
}

/// Reads the file's text; lines that do not parse are skipped.
pub fn parse(text: &str) -> Known {
    text.lines()
        .filter_map(|line| {
            let mut parts = line.splitn(5, '\t');
            let hash = parts.next()?.trim().to_ascii_lowercase();
            if hash.len() != 40 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            let file = parts.next()?.trim().parse::<usize>().ok()?;
            let kind = some(parts.next().unwrap_or_default());
            let id = some(parts.next().unwrap_or_default());
            let video = match (kind, id) {
                (Some(kind), Some(id)) => Some(VideoRef::new(ContentType::new(kind), id)),
                _ => None,
            };
            let title = parts.next().and_then(some);
            Some((hash, KnownEntry { file, video, title }))
        })
        .collect()
}

/// The file's text.
pub fn format(known: &Known) -> String {
    known
        .iter()
        .map(|(hash, e)| {
            let (kind, id) = e
                .video
                .as_ref()
                .map_or((String::new(), String::new()), |v| {
                    (clean(v.content_type.as_str()), clean(&v.id))
                });
            let title = e.title.as_deref().map(clean).unwrap_or_default();
            format!("{hash}\t{}\t{kind}\t{id}\t{title}\n", e.file)
        })
        .collect()
}

fn path(dir: &Path) -> PathBuf {
    dir.join(FILE)
}

/// Loads the list from the download folder; a missing file is an empty list.
pub fn load(dir: &Path) -> Known {
    std::fs::read_to_string(path(dir))
        .map(|text| parse(&text))
        .unwrap_or_default()
}

/// Saves the list: written to a temporary file, then renamed over the old one.
pub fn save(dir: &Path, known: &Known) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!("{FILE}.tmp"));
    std::fs::write(&tmp, format(known))?;
    std::fs::rename(tmp, path(dir))
}

#[cfg(test)]
mod tests {
    use super::*;

    const HASH: &str = "0123456789abcdef0123456789abcdef01234567";

    #[test]
    fn entries_survive_a_round_trip() {
        let mut known = Known::new();
        known.insert(
            HASH.to_string(),
            KnownEntry {
                file: 3,
                video: Some(VideoRef::new(ContentType::new("series"), "tt9:1:2")),
                title: Some("Show\tS1E2\n".to_string()),
            },
        );
        known.insert(
            "f".repeat(40),
            KnownEntry {
                file: 0,
                video: None,
                title: None,
            },
        );
        let back = parse(&format(&known));
        assert_eq!(back.len(), 2);
        let entry = back.get(HASH).expect("entry");
        assert_eq!(entry.file, 3);
        assert_eq!(entry.video.as_ref().map(|v| v.id.as_str()), Some("tt9:1:2"));
        assert_eq!(
            entry.title.as_deref(),
            Some("Show S1E2"),
            "no tabs or newlines"
        );
        assert_eq!(
            back.get(&"f".repeat(40)).and_then(|e| e.video.clone()),
            None
        );
    }

    #[test]
    fn broken_lines_are_skipped() {
        let text =
            format!("nothex\t1\tmovie\ttt1\tX\n{HASH}\tnot-a-number\tmovie\ttt1\tX\n{HASH}\t2\n");
        let known = parse(&text);
        assert_eq!(known.len(), 1);
        assert_eq!(known.get(HASH).map(|e| e.file), Some(2));
    }
}
