# 040: A downloads port; kept files are the backend's

- **Status:** accepted (step T8 of `duckly-torrent.md`; user decisions D2, D7, D8). Replaces the plan in that doc to store downloads in `data.db` (migration 3) and serve them as `QueryKind::Downloads`.
- **Context:** The user chooses per playback whether a torrent file stays (decision 037), may change the choice later, and kept files keep seeding, also after a restart. The files, their progress and the seeding all live in the torrent backend; the core decides nothing about them.
- **Decision:**
  - New port `Downloads` (`list`, `set_keep`, `set_seeding`, `remove`) with `DownloadError` and the Null Object `NoDownloads`. `DownloadInfo` (model) shows title, name, size, downloaded, uploaded, complete, kept, seeding, paused, watching.
  - `EngineHandle::downloads/set_keep/set_seeding/remove_download` call the injected port directly, like `fetch_image`: no reducer round trip, because there is no core decision to make. `downloads()` is a snapshot; front ends refresh it (once a second is plenty).
  - `LibrqbitBackend` implements it. Kept torrents are written to `<download dir>/kept.tsv` (hash, seeding, title; written atomically, broken lines skipped). librqbit session persistence and fast resume are on (`<download dir>/.session`), so torrents and their progress survive a restart; `resume()` (called by the facade in the background at start) starts librqbit right away when there are kept torrents, so they seed without waiting for a playback.
  - Keeping a cached torrent unpauses it so it completes, then seeds. Releasing a kept one returns it to the cache policy (decision 039). Only kept torrents can have seeding turned on or off. Removing deletes the files.
  - `ResolveCtx.title` (filled by the core from the meta it knows) gives the list a human title.
  - A torrent restored after a restart without a recorded use ages from when it is first seen, so the cache policy can pause and remove it.
  - CLI: `downloads`, `downloads keep|seed <id> on|off`, `downloads remove <id>`.
- **Consequences:** The downloads list is a pull API for now; a push subscription can come when the app needs it. Kept files stay inside the download folder; moving completed ones to a user folder (D7, optional) is left for later.
