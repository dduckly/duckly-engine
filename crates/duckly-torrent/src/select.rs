//! Which file of a torrent to play.

/// One file inside a torrent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TorrentFile {
    /// Position in the torrent's file list.
    pub index: usize,
    /// Path inside the torrent, `/`-separated.
    pub path: String,
    /// Size in bytes.
    pub len: u64,
}

const VIDEO: [&str; 12] = [
    "mkv", "mp4", "m4v", "avi", "webm", "mov", "ts", "m2ts", "wmv", "flv", "mpg", "mpeg",
];

fn is_video(path: &str) -> bool {
    path.rsplit_once('.')
        .is_some_and(|(_, ext)| VIDEO.contains(&ext.to_ascii_lowercase().as_str()))
}

/// The file to play: `wanted` when it exists; otherwise the largest video file; otherwise
/// the largest file. Ties go to the earlier file. `None` for an empty list.
pub fn choose_file(files: &[TorrentFile], wanted: Option<u32>) -> Option<usize> {
    if let Some(wanted) = wanted.and_then(|w| usize::try_from(w).ok()) {
        if files.iter().any(|f| f.index == wanted) {
            return Some(wanted);
        }
    }
    let largest = |videos_only: bool| {
        files
            .iter()
            .filter(|f| !videos_only || is_video(&f.path))
            .fold(None::<&TorrentFile>, |best, f| match best {
                Some(b) if b.len >= f.len => Some(b),
                _ => Some(f),
            })
            .map(|f| f.index)
    };
    largest(true).or_else(|| largest(false))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(list: &[(&str, u64)]) -> Vec<TorrentFile> {
        list.iter()
            .enumerate()
            .map(|(index, (path, len))| TorrentFile {
                index,
                path: (*path).to_string(),
                len: *len,
            })
            .collect()
    }

    #[test]
    fn the_wanted_file_wins_when_it_exists() {
        let list = files(&[("a.mkv", 10), ("b.srt", 1), ("c.mkv", 99)]);
        assert_eq!(choose_file(&list, Some(1)), Some(1));
        assert_eq!(
            choose_file(&list, Some(7)),
            Some(2),
            "unknown index: largest video"
        );
    }

    #[test]
    fn otherwise_the_largest_video_then_the_largest_file() {
        let list = files(&[
            ("sample.mkv", 5),
            ("Movie/movie.MP4", 50),
            ("extras.zip", 900),
        ]);
        assert_eq!(choose_file(&list, None), Some(1));
        let no_video = files(&[("a.txt", 5), ("b.iso", 50)]);
        assert_eq!(choose_file(&no_video, None), Some(1));
        let tie = files(&[("a.mkv", 5), ("b.mkv", 5)]);
        assert_eq!(choose_file(&tie, None), Some(0));
        assert_eq!(choose_file(&[], Some(0)), None);
    }
}
