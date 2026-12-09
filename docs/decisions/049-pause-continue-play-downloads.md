# 049: Pausing, continuing and playing downloads

- **Status:** accepted (app request, 2026-12-08).
- **Context:** The Downloads screen needs Pause / Continue per item and for all, and Play for any download, finished or not. Before this, a cached download could only be continued by keeping it, and the app played finished files straight from disk: no gateway, no progress for continue watching, and nothing for unfinished ones. The engine did not remember which video a download was.
- **Decision:**
  - **Pause and continue:** `Downloads::set_paused(id, paused)`, `EngineHandle::set_paused`, `pause_all`, `resume_all`. The keep choice does not change.
    - Kept download: the same as seeding on or off; the choice is saved (`kept.tsv`) and holds after a restart.
    - Cached download: Continue lets it finish. The cache policy neither pauses nor deletes it while it is incomplete (`TorrentUse.finishing`); once complete it is paused again after the grace period, because cached files are not shared. Pause stops it now.
  - **What a download was played as:** `ResolveCtx.video` and `StreamOptions.video` carry the video being played. The torrent backend records, per torrent, the file last played, its video and title in `<download dir>/downloads.tsv` (atomic write, survives restarts, forgotten when the download is removed or evicted). `DownloadInfo.video` shows it. Cached titles now survive restarts too.
  - **Play a download:** `Command::PlayDownload(id)` / `EngineHandle::play_download(id) -> Playback`. The core asks the engine to look the download up (`Effect::OpenDownload` → `Downloads::source` → `Msg::DownloadOpened`), then resolves it like a stream: torrent resolver, gateway, `PlaybackReady`. Its progress counts for continue watching and it resumes where the user stopped. The id must be an existing download, so a client cannot make the engine fetch an arbitrary torrent.
  - A download from before this change has no video: it plays, but without progress or stream memory (`PendingPlay.record = false`). A single-file torrent without a record plays its only file; a multi-file one without a record cannot be played this way.
  - A torrent with several played files (a season pack) remembers the last one; `play_download` plays that file.
  - CLI: `downloads pause|continue <id>`, `downloads pause-all|continue-all`, `downloads play <id>`; `play` and `downloads play` send `Stopped` when the user presses Enter.
- **Consequences:** The app plays every download through the engine and needs no file paths. Continuing a complete cached download makes it share for up to the grace period before it is paused again.
