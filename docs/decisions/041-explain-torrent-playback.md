# 041: Explaining a torrent playback

- **Status:** accepted (step T7 of `duckly-torrent.md`, the part left open by decision 039).
- **Context:** When a torrent stream stalls, the user (and we) need to see why: is it still checking files, does it have peers, how fast is it, where is the player reading. `explain` so far covers views (which addon answered, which failed); a playback is not a view.
- **Decision:**
  - `DownloadInfo` gets `activity: DownloadActivity` (`#[serde(default)]`): `starting`, `error`, `peers` (connected), `peers_known`, `down_rate`, `up_rate` (bytes per second) and `read_at` (the player's last read position, only while watching).
  - The librqbit backend fills it from `TorrentStats` and records `read_at` on every `read_at` call of the torrent file source.
  - Pure formatter `explain_downloads(&[DownloadInfo]) -> String` in the engine's diagnostics, and `EngineHandle::explain_playback()`, which explains the downloads being watched. Direct streams have nothing to show and say so.
  - `human_bytes` moves to the engine (re-exported by the facade) so the CLI and the app format sizes alike.
  - CLI: while `play` serves a torrent, `s` + Enter prints the state; `downloads` shows peers and speeds of active items.
- **Not done:** the buffered byte range ahead of the player. librqbit 9.1 keeps its piece bitmap crate-private (`with_chunk_tracker`), so the engine cannot read it. `read_at` together with the download progress is shown instead. Waiting for metadata happens before the playback exists; that wait is already bounded by the resolver timeout (30 s) and reported as a playback failure.
- **Consequences:** The app can show a status line (peers, speed) under the player from `downloads()` without new API. Old JSON without `activity` still parses.
