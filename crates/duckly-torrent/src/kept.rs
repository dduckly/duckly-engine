//! Which torrents the user keeps, stored next to the data so the choice survives a
//! restart (decision 040). One line per torrent: `<info hash>\t<1|0 seeding>\t<title>`.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

/// A kept torrent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptEntry {
    /// Shared with other peers once complete.
    pub seeding: bool,
    /// What the user played.
    pub title: Option<String>,
}

/// Kept torrents by info hash.
pub type Kept = BTreeMap<String, KeptEntry>;

const FILE: &str = "kept.tsv";

fn clean(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_string()
}

/// Reads the file's text; lines that do not parse are skipped.
pub fn parse(text: &str) -> Kept {
    text.lines()
        .filter_map(|line| {
            let mut parts = line.splitn(3, '\t');
            let hash = parts.next()?.trim().to_ascii_lowercase();
            if hash.len() != 40 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            let seeding = match parts.next()?.trim() {
                "1" => true,
                "0" => false,
                _ => return None,
            };
            let title = parts.next().map(clean).filter(|t| !t.is_empty());
            Some((hash, KeptEntry { seeding, title }))
        })
        .collect()
}

/// The file's text.
pub fn format(kept: &Kept) -> String {
    kept.iter()
        .map(|(hash, entry)| {
            let seeding = if entry.seeding { "1" } else { "0" };
            let title = entry.title.as_deref().map(clean).unwrap_or_default();
            format!("{hash}\t{seeding}\t{title}\n")
        })
        .collect()
}

fn path(dir: &Path) -> PathBuf {
    dir.join(FILE)
}

/// Loads the kept list from the download folder; a missing file is an empty list.
pub fn load(dir: &Path) -> Kept {
    std::fs::read_to_string(path(dir))
        .map(|text| parse(&text))
        .unwrap_or_default()
}

/// Saves the list: written to a temporary file, then renamed over the old one.
pub fn save(dir: &Path, kept: &Kept) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!("{FILE}.tmp"));
    std::fs::write(&tmp, format(kept))?;
    std::fs::rename(tmp, path(dir))
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "0123456789abcdef0123456789abcdef01234567";

    #[test]
    fn entries_survive_a_round_trip() {
        let mut kept = Kept::new();
        kept.insert(
            A.to_string(),
            KeptEntry {
                seeding: true,
                title: Some("The\tMatrix\n(1999)".to_string()),
            },
        );
        kept.insert(
            "f".repeat(40),
            KeptEntry {
                seeding: false,
                title: None,
            },
        );
        let parsed = parse(&format(&kept));
        assert_eq!(parsed.len(), 2);
        assert_eq!(
            parsed.get(A).and_then(|e| e.title.clone()).as_deref(),
            Some("The Matrix (1999)"),
            "control characters never break the line format"
        );
        assert_eq!(parsed.get(&"f".repeat(40)).map(|e| e.seeding), Some(false));
    }

    #[test]
    fn broken_lines_are_skipped() {
        let text = format!(
            "not a hash\t1\tx\n{A}\tmaybe\tx\n{}\t1\n\n{A}\t0\tOK\n",
            A.to_uppercase()
        );
        let parsed = parse(&text);
        assert_eq!(parsed.len(), 1);
        assert_eq!(
            parsed.get(A).map(|e| e.seeding),
            Some(false),
            "the last line wins"
        );
    }

    #[test]
    fn the_file_is_written_and_read_back() {
        let dir = std::env::temp_dir().join(format!("duckly-kept-{}", std::process::id()));
        let mut kept = Kept::new();
        kept.insert(
            A.to_string(),
            KeptEntry {
                seeding: true,
                title: Some("Film".to_string()),
            },
        );
        save(&dir, &kept).expect("saved");
        assert_eq!(load(&dir), kept);
        assert!(load(&dir.join("missing")).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}
