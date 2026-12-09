//! When cached torrents stop and when their data is deleted. Pure: the backend reports
//! what it has, `plan` decides, the backend carries it out (decision 039).

use std::num::NonZeroU32;
use std::time::{Duration, Instant};

const GIB: u64 = 1024 * 1024 * 1024;

/// Limits for torrents that are not kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CachePolicy {
    /// A torrent nobody streams stays active this long ("pause, then continue", next
    /// episode in the same pack), then it is paused.
    pub grace: Duration,
    /// Most bytes all cached (not kept) torrents may take on disk together.
    pub cache_cap: u64,
}

impl Default for CachePolicy {
    /// 5 minutes of grace, 10 GiB of cache.
    fn default() -> Self {
        Self {
            grace: Duration::from_secs(5 * 60),
            cache_cap: 10 * GIB,
        }
    }
}

/// Smallest upload limit that works, in bytes per second. librqbit uploads in blocks of
/// 16 KiB, and its rate limiter cannot let a block through that is larger than the rate.
pub const MIN_UPLOAD_LIMIT: u32 = 32 * 1024;

/// Upload speed limits in bytes per second; `None` is no limit (decision 042).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct UploadLimits {
    /// While a player streams a torrent.
    pub while_watching: Option<NonZeroU32>,
    /// While nothing is watched: kept files seeding in the background.
    pub seeding: Option<NonZeroU32>,
}

impl UploadLimits {
    /// The limit that applies now, raised to [`MIN_UPLOAD_LIMIT`].
    pub fn now(&self, watching: bool) -> Option<NonZeroU32> {
        let limit = if watching {
            self.while_watching
        } else {
            self.seeding
        };
        limit.and_then(|l| NonZeroU32::new(l.get().max(MIN_UPLOAD_LIMIT)))
    }
}

/// What the backend knows about one torrent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TorrentUse {
    /// Info hash (lowercase hex).
    pub info_hash: String,
    /// File streams open on it right now (players reading).
    pub open_streams: usize,
    /// When a stream was last opened or closed.
    pub last_used: Instant,
    /// Not downloading or uploading.
    pub paused: bool,
    /// Bytes of it on disk.
    pub bytes: u64,
    /// The user keeps it: never paused or deleted here (it keeps seeding).
    pub kept: bool,
    /// The user asked it to go on and it is not complete yet: not paused or deleted
    /// here until it is (decision 049).
    pub finishing: bool,
}

/// What to do with a torrent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CacheAction {
    /// Stop downloading and uploading; the data stays for a quick restart.
    Pause(String),
    /// Remove the torrent and its data.
    Delete(String),
}

/// Cached torrents nobody streams are paused once the grace period is over. While the
/// cache is over its cap, the least recently used of those idle torrents are deleted.
/// Torrents being streamed, still in their grace period, or kept are never touched.
pub fn plan(uses: &[TorrentUse], now: Instant, policy: &CachePolicy) -> Vec<CacheAction> {
    let idle = |u: &TorrentUse| {
        !u.kept
            && !u.finishing
            && u.open_streams == 0
            && now.saturating_duration_since(u.last_used) >= policy.grace
    };
    let mut actions: Vec<CacheAction> = uses
        .iter()
        .filter(|u| idle(u) && !u.paused)
        .map(|u| CacheAction::Pause(u.info_hash.clone()))
        .collect();

    let mut cached: u64 = uses.iter().filter(|u| !u.kept).map(|u| u.bytes).sum();
    let mut candidates: Vec<&TorrentUse> = uses.iter().filter(|u| idle(u)).collect();
    candidates.sort_by(|a, b| {
        a.last_used
            .cmp(&b.last_used)
            .then(a.info_hash.cmp(&b.info_hash))
    });
    for victim in candidates {
        if cached <= policy.cache_cap {
            break;
        }
        cached = cached.saturating_sub(victim.bytes);
        actions.retain(|a| *a != CacheAction::Pause(victim.info_hash.clone()));
        actions.push(CacheAction::Delete(victim.info_hash.clone()));
    }
    actions
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: Duration = Duration::from_secs(60);

    fn policy(cap: u64) -> CachePolicy {
        CachePolicy {
            grace: 5 * MIN,
            cache_cap: cap,
        }
    }

    fn torrent(hash: &str, idle_for: Duration, now: Instant) -> TorrentUse {
        TorrentUse {
            info_hash: hash.to_string(),
            open_streams: 0,
            last_used: now - idle_for,
            paused: false,
            bytes: 100,
            kept: false,
            finishing: false,
        }
    }

    #[test]
    fn idle_torrents_pause_after_the_grace_period() {
        let now = Instant::now() + 60 * MIN;
        let uses = [
            torrent("idle", 6 * MIN, now),
            torrent("grace", 4 * MIN, now),
            TorrentUse {
                open_streams: 1,
                ..torrent("watching", 30 * MIN, now)
            },
            TorrentUse {
                kept: true,
                ..torrent("kept", 30 * MIN, now)
            },
            TorrentUse {
                paused: true,
                ..torrent("paused", 30 * MIN, now)
            },
        ];
        assert_eq!(
            plan(&uses, now, &policy(u64::MAX)),
            [CacheAction::Pause("idle".to_string())]
        );
    }

    #[test]
    fn over_the_cap_the_least_recently_used_idle_torrents_are_deleted() {
        let now = Instant::now() + 60 * MIN;
        let uses = [
            torrent("old", 50 * MIN, now),
            TorrentUse {
                paused: true,
                ..torrent("oldest", 55 * MIN, now)
            },
            torrent("recent", 10 * MIN, now),
            torrent("grace", 1 * MIN, now),
            TorrentUse {
                open_streams: 2,
                ..torrent("watching", 59 * MIN, now)
            },
        ];
        // 500 bytes cached (the watched and grace ones count too, but cannot go), cap 300:
        // deleting the two oldest idle ones is enough; the third is only paused.
        assert_eq!(
            plan(&uses, now, &policy(300)),
            [
                CacheAction::Pause("recent".to_string()),
                CacheAction::Delete("oldest".to_string()),
                CacheAction::Delete("old".to_string()),
            ]
        );
    }

    #[test]
    fn deletion_stops_as_soon_as_the_cache_fits() {
        let now = Instant::now() + 60 * MIN;
        let uses = [
            torrent("a", 30 * MIN, now),
            torrent("b", 20 * MIN, now),
            torrent("c", 10 * MIN, now),
        ];
        let deleted = plan(&uses, now, &policy(0))
            .into_iter()
            .filter(|a| matches!(a, CacheAction::Delete(_)))
            .count();
        assert_eq!(deleted, 3, "cap 0 empties the cache");
        assert_eq!(
            plan(&uses, now, &policy(200)),
            [
                CacheAction::Pause("b".to_string()),
                CacheAction::Pause("c".to_string()),
                CacheAction::Delete("a".to_string()),
            ]
        );
    }

    #[test]
    fn kept_files_neither_count_nor_go() {
        let now = Instant::now() + 60 * MIN;
        let uses = [
            TorrentUse {
                kept: true,
                bytes: 10_000,
                ..torrent("kept", 50 * MIN, now)
            },
            torrent("cached", 50 * MIN, now),
        ];
        assert_eq!(
            plan(&uses, now, &policy(150)),
            [CacheAction::Pause("cached".to_string())],
            "100 cached bytes are under the cap; the kept 10 000 do not count"
        );
    }

    #[test]
    fn when_nothing_is_idle_the_cap_waits() {
        let now = Instant::now() + 60 * MIN;
        let uses = [TorrentUse {
            open_streams: 1,
            bytes: 1_000,
            ..torrent("watching", 50 * MIN, now)
        }];
        assert!(plan(&uses, now, &policy(10)).is_empty());
    }

    #[test]
    fn the_upload_limit_follows_what_is_going_on() {
        let kib = |k: u32| NonZeroU32::new(k * 1024);
        let limits = UploadLimits {
            while_watching: kib(500),
            seeding: kib(100),
        };
        assert_eq!(limits.now(true), kib(500));
        assert_eq!(limits.now(false), kib(100));
        assert_eq!(
            UploadLimits::default().now(true),
            None,
            "no limit by default"
        );
        let tiny = UploadLimits {
            while_watching: kib(1),
            seeding: None,
        };
        assert_eq!(tiny.now(true), NonZeroU32::new(MIN_UPLOAD_LIMIT));
        assert_eq!(tiny.now(false), None);
    }

    #[test]
    fn a_cached_torrent_the_user_continued_is_finished_first() {
        let now = Instant::now() + 60 * MIN;
        let uses = [
            TorrentUse {
                finishing: true,
                bytes: 500,
                ..torrent("continued", 30 * MIN, now)
            },
            torrent("idle", 30 * MIN, now),
        ];
        let actions = plan(&uses, now, &policy(100));
        assert_eq!(
            actions,
            [CacheAction::Delete("idle".to_string())],
            "neither paused nor deleted while it finishes, even over the cap"
        );
    }
}
