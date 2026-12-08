//! What to download, read from an addon's `StreamSource::Torrent`: a checked info hash, the
//! wanted file and the trackers that passed the security rules.

use duckly_model::{StreamSource, Url};
use duckly_ports::{Purpose, Trust, UrlVetter, VetContext};

/// Most trackers taken from one stream; addons sometimes list dozens.
pub const MAX_TRACKERS: usize = 20;

/// A torrent the engine may add.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TorrentSpec {
    /// Version 1 info hash: 40 lowercase hex characters.
    pub info_hash: String,
    /// Index of the wanted file, as the addon gave it.
    pub file_idx: Option<u32>,
    /// Trackers that passed the vetter (`udp`/`http`/`https`, public hosts), deduplicated.
    pub trackers: Vec<Url>,
    /// Source entries that were dropped: blocked or malformed trackers, unknown forms.
    pub dropped: usize,
}

/// The source cannot be turned into a torrent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpecError {
    /// Not a `StreamSource::Torrent`.
    NotATorrent,
    /// The info hash is not 40 hex characters.
    BadInfoHash,
}

impl std::fmt::Display for SpecError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotATorrent => f.write_str("not a torrent source"),
            Self::BadInfoHash => f.write_str("the info hash is not 40 hex characters"),
        }
    }
}

impl TorrentSpec {
    /// Reads a torrent source. Entries of `sources` are `tracker:<url>` (kept when the
    /// vetter allows them for `Purpose::Tracker`), `dht:<hash>` (DHT is always on, so
    /// nothing to do) or anything else (dropped).
    pub fn from_source(source: &StreamSource, vetter: &dyn UrlVetter) -> Result<Self, SpecError> {
        let StreamSource::Torrent {
            info_hash,
            file_idx,
            sources,
        } = source
        else {
            return Err(SpecError::NotATorrent);
        };
        let info_hash = info_hash.trim().to_ascii_lowercase();
        if info_hash.len() != 40 || !info_hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(SpecError::BadInfoHash);
        }
        let ctx = VetContext {
            trust: Trust::Remote,
            purpose: Purpose::Tracker,
        };
        let mut trackers: Vec<Url> = Vec::new();
        let mut dropped = 0;
        for entry in sources {
            let entry = entry.trim();
            if entry.starts_with("dht:") {
                continue;
            }
            let tracker = entry
                .strip_prefix("tracker:")
                .and_then(|text| Url::parse(text).ok())
                .filter(|url| vetter.vet(url, ctx).is_ok());
            match tracker {
                Some(url) if trackers.len() < MAX_TRACKERS => {
                    if !trackers.contains(&url) {
                        trackers.push(url);
                    }
                }
                _ => dropped += 1,
            }
        }
        Ok(Self {
            info_hash,
            file_idx: *file_idx,
            trackers,
            dropped,
        })
    }

    /// `magnet:?xt=urn:btih:<hash>&tr=<tracker>...`, trackers percent-encoded.
    pub fn magnet(&self) -> String {
        let mut magnet = format!("magnet:?xt=urn:btih:{}", self.info_hash);
        for tracker in &self.trackers {
            magnet.push_str("&tr=");
            magnet.extend(url::form_urlencoded::byte_serialize(
                tracker.as_str().as_bytes(),
            ));
        }
        magnet
    }
}

#[cfg(test)]
mod tests {
    use duckly_net::DefaultUrlVetter;

    use super::*;

    const HASH: &str = "0123456789ABCDEF0123456789abcdef01234567";

    fn torrent(sources: &[&str]) -> StreamSource {
        StreamSource::Torrent {
            info_hash: HASH.to_string(),
            file_idx: Some(2),
            sources: sources.iter().map(|s| (*s).to_string()).collect(),
        }
    }

    #[test]
    fn hashes_are_checked_and_lowercased() {
        let spec = TorrentSpec::from_source(&torrent(&[]), &DefaultUrlVetter).expect("valid");
        assert_eq!(spec.info_hash, HASH.to_ascii_lowercase());
        assert_eq!(spec.file_idx, Some(2));
        for bad in ["", "abc", &"g".repeat(40), &"a".repeat(41), &"a".repeat(64)] {
            let source = StreamSource::Torrent {
                info_hash: bad.to_string(),
                file_idx: None,
                sources: Vec::new(),
            };
            assert_eq!(
                TorrentSpec::from_source(&source, &DefaultUrlVetter),
                Err(SpecError::BadInfoHash),
                "{bad:?}"
            );
        }
        let url = StreamSource::Url {
            url: Url::parse("https://x.example.com/a.mp4").expect("url"),
        };
        assert_eq!(
            TorrentSpec::from_source(&url, &DefaultUrlVetter),
            Err(SpecError::NotATorrent)
        );
    }

    #[test]
    fn only_public_trackers_are_kept() {
        let spec = TorrentSpec::from_source(
            &torrent(&[
                "tracker:udp://tracker.example.com:1337/announce",
                "tracker:https://t.example.org/announce", // HTTP: remote gets UDP only
                "tracker:udp://t.example.org:80/announce",
                "tracker:udp://tracker.example.com:1337/announce", // duplicate
                "tracker:http://192.168.1.1:6969/announce",        // LAN
                "tracker:udp://127.0.0.1:1/announce",              // loopback
                "tracker:wss://t.example.org",                     // scheme
                "tracker:not a url",
                "dht:0123456789abcdef0123456789abcdef01234567",
                "something-else",
            ]),
            &DefaultUrlVetter,
        )
        .expect("valid");
        let kept: Vec<&str> = spec.trackers.iter().map(Url::as_str).collect();
        assert_eq!(
            kept,
            [
                "udp://tracker.example.com:1337/announce",
                "udp://t.example.org:80/announce"
            ]
        );
        assert_eq!(spec.dropped, 6);
    }

    #[test]
    fn at_most_twenty_trackers_are_taken() {
        let many: Vec<String> = (0..30)
            .map(|i| format!("tracker:udp://t{i}.example.com:80/announce"))
            .collect();
        let refs: Vec<&str> = many.iter().map(String::as_str).collect();
        let spec = TorrentSpec::from_source(&torrent(&refs), &DefaultUrlVetter).expect("valid");
        assert_eq!(spec.trackers.len(), MAX_TRACKERS);
        assert_eq!(spec.dropped, 10);
    }

    #[test]
    fn the_magnet_carries_the_hash_and_encoded_trackers() {
        let spec = TorrentSpec::from_source(
            &torrent(&["tracker:udp://tracker.example.com:1337/announce"]),
            &DefaultUrlVetter,
        )
        .expect("valid");
        assert_eq!(
            spec.magnet(),
            "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567\
             &tr=udp%3A%2F%2Ftracker.example.com%3A1337%2Fannounce"
        );
    }
}
