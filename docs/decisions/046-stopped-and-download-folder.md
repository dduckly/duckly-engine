# 046: Stopping playback early, and where downloads are

- **Status:** accepted (app requests 1 and 5, 2026-12-08).
- **Context:** When the user quits the player before the end, the app could send `Ended` (marks the video watched, wrong) or nothing (the gateway session stays open until its 10 min idle timeout, so a torrent keeps downloading and the grace period starts late). The app also had to guess the downloads folder from the engine's rule.
- **Decision:**
  - `PlayerReport::Stopped`: saves the current progress, closes the gateway session (`Effect::Unpublish`) and ends the playback. It does not mark the video watched and emits no notice. Positions past the watched threshold were already marked watched by the `Position` reports. After `Stopped`, further reports are ignored until the next playback. JSON: `{"player_report":"stopped"}`.
  - `Downloads::folder() -> Option<PathBuf>` (default method, `None`); the librqbit backend returns its download folder. `EngineHandle::download_folder()` passes it on, so the app shows or opens the real folder.
- **Consequences:** A torrent stopped early is paused after the usual grace period (5 min) counted from the stop. The downloads list stays a pull snapshot; a push subscription is still open (low priority).
