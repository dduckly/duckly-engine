//! What a client can ask for.

use duckly_model::{
    ContentType, Extras, MediaRef, Preferences, ProviderId, QueryId, ResourceKind, StreamId,
    SubtitleHints, VideoRef,
};
use serde::{Deserialize, Serialize};

/// What a live query asks for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum QueryKind {
    /// Installed providers and their health.
    Addons,
    /// One shelf per feed catalog of every enabled provider.
    Home,
    /// One catalog of one provider, with paging.
    Shelf {
        /// The provider.
        provider: ProviderId,
        /// Catalog id.
        catalog_id: String,
        /// Catalog content type.
        content_type: ContentType,
        /// Genre and other extras (`skip` is managed by `LoadMore`).
        extras: Extras,
    },
    /// Free-text search across all enabled providers.
    Search {
        /// What the user typed.
        text: String,
    },
    /// Details of one item.
    Meta(MediaRef),
    /// Playable sources for one video, ranked.
    Streams(VideoRef),
    /// Videos started but not finished, most recent first (decision 043).
    Continue,
    /// The user's preferences (decision 045).
    Preferences,
    /// Saved titles, most recently added first (decision 047).
    Library,
    /// Subtitles for one video.
    Subtitles {
        /// The video.
        video: VideoRef,
        /// Facts about the file that help matching.
        hints: SubtitleHints,
    },
}

/// What the player tells the engine while playing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PlayerReport {
    /// Current position, sent regularly.
    Position {
        /// Position in milliseconds.
        position_ms: u64,
        /// Length of the video, when known.
        duration_ms: Option<u64>,
    },
    /// Playback was paused.
    Paused,
    /// Playback reached the end.
    Ended,
    /// The user closed the player before the end (decision 046). The position is saved,
    /// the video is not marked watched, and a gateway session is closed at once.
    Stopped,
    /// The player failed.
    Error(String),
}

/// Something a client asks the engine to do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Command {
    /// Start a live query. Reusing an id replaces the old query.
    Subscribe {
        /// Chosen by the caller (the engine hands them out).
        id: QueryId,
        /// What to look for.
        kind: QueryKind,
    },
    /// Stop a live query and cancel everything it still waits for.
    Unsubscribe(QueryId),
    /// Load the next page of a shelf query, or of one row of a home query.
    LoadMore {
        /// The shelf or home query.
        id: QueryId,
        /// For a home query: which row (index in `HomeView::shelves`).
        #[serde(default)]
        shelf: Option<u32>,
    },
    /// Fetch a manifest and answer with `Event::InstallPreview`. Nothing is installed yet.
    InstallAddon {
        /// The manifest URL as the user typed it.
        url: String,
        /// The user says it runs on their machine or LAN: http and private addresses
        /// are allowed for it.
        #[serde(default)]
        local: bool,
    },
    /// Install what a preview showed.
    ConfirmInstall {
        /// Id from `InstallPreview`.
        preview_id: u64,
    },
    /// Uninstall a provider.
    RemoveAddon(ProviderId),
    /// Switch a provider on or off.
    EnableAddon(ProviderId, bool),
    /// New provider priority, first is most preferred.
    ReorderAddons(Vec<ProviderId>),
    /// Fetch the manifest again now (it is also refreshed every 24 h).
    RefreshAddon(ProviderId),
    /// Which resources a provider may receive requests for. `None` allows all.
    SetAddonScopes {
        /// The provider.
        provider: ProviderId,
        /// Allowed resources.
        scopes: Option<Vec<ResourceKind>>,
    },
    /// Whether the video file hash may be sent to a provider (subtitle matching).
    SetSendVideoHash {
        /// The provider.
        provider: ProviderId,
        /// Allowed or not.
        allowed: bool,
    },
    /// Prepare a stream for the player. Answered with `PlaybackReady` or `PlaybackFailed`.
    PreparePlayback {
        /// A stream from a live `Streams` query.
        stream: StreamId,
        /// The video it plays.
        video: VideoRef,
        /// Keep the downloaded file after watching (only for streams with `can_keep`).
        /// Missing in older clients, which means `false`.
        #[serde(default)]
        keep: bool,
    },
    /// Progress from the player.
    PlayerReport(PlayerReport),
    /// Mark a video as watched or not.
    MarkWatched {
        /// The video.
        video: VideoRef,
        /// New state.
        watched: bool,
    },
    /// Replace the user's preferences (all fields at once). Open stream and subtitle
    /// lists are ranked again.
    SetPreferences(Preferences),
    /// Save a title to the library. Its name and poster come from what the engine has
    /// loaded (open details, a home row, a search). Already saved: nothing happens.
    LibraryAdd(MediaRef),
    /// Take a title out of the library.
    LibraryRemove(MediaRef),
    /// Play a download again through the gateway, finished or not (decision 049).
    /// Answered like `PreparePlayback`. The id is `DownloadInfo::id`.
    PlayDownload(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_clients_without_keep_still_parse() {
        let json =
            r#"{"prepare_playback":{"stream":"s1","video":{"content_type":"movie","id":"tt1"}}}"#;
        let parsed: Result<Command, _> = serde_json::from_str(json);
        assert!(
            matches!(parsed, Ok(Command::PreparePlayback { keep: false, .. })),
            "{parsed:?}"
        );
    }

    #[test]
    fn continue_watching_is_a_plain_query_kind() {
        let json = r#"{"subscribe":{"id":7,"kind":"continue"}}"#;
        let parsed: Result<Command, _> = serde_json::from_str(json);
        assert!(
            matches!(
                parsed,
                Ok(Command::Subscribe {
                    kind: QueryKind::Continue,
                    ..
                })
            ),
            "{parsed:?}"
        );
    }

    #[test]
    fn stopped_is_a_plain_player_report() {
        let parsed: Result<Command, _> = serde_json::from_str(r#"{"player_report":"stopped"}"#);
        assert!(
            matches!(parsed, Ok(Command::PlayerReport(PlayerReport::Stopped))),
            "{parsed:?}"
        );
    }
}
