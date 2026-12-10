# 048: Downloads are listed from the start

- **Status:** accepted (2026-12-08, reported by the app).
- **Context:** After a restart the downloads list stayed empty until the first new torrent: `list()` needs the librqbit session, and `resume()` started it only when there were kept torrents. Cached torrents were on disk and in librqbit's saved session (`<download dir>/.session/session.json`) but not loaded. Torrents that were still active when the app quit would also come back active (fast resume) and go on downloading or sharing with nobody watching.
- **Decision:**
  - `resume()` (run once at engine start) also starts librqbit when its saved session lists any torrent. The check reads `session.json` and looks for an `info_hash` field; an empty session (`{"torrents":{}}`) or no file means nothing to load.
  - Right after starting, every restored torrent that is not kept and has no open stream is paused. Kept torrents keep their own state (seeding on or off). Cached ones then follow the cache rules as before: kept on disk, deleted when the cache cap needs room, played again on demand (a paused torrent is unpaused when it is streamed).
  - Rejected: reading `session.json` to build the list without starting librqbit. It couples us to librqbit's file format, and keep/remove/seed would have to start librqbit anyway.
- **Consequences:** With downloads on disk, the app opens librqbit's listen port and joins the DHT at start even when the user watches nothing. That was already the case with kept torrents; paused torrents are not announced. Removing all downloads returns to the old behaviour (librqbit starts with the first torrent). A playback that starts within the first moment after launch is not paused, because torrents with an open stream are skipped.

## Addendum (2026-12-10): a pause during the start check is lost

The swarm test `cached_downloads_are_listed_after_a_restart_and_come_back_paused` failed on the Mac with "cannot resume the torrent: torrent is already live". In librqbit 9.1 a pause asked for while a restored torrent checks its files only sets the `paused` flag; when the check passes, the torrent goes live anyway. The flag then says paused while it runs, and unpausing fails.

- Pauses now wait (up to 30 s) until the check is done, then pause a live torrent (`pause_when_checked`). The sweeper pauses only live torrents and tries the others on its next round.
- "Paused" is read from the torrent's state (paused or failed), not from librqbit's flag (`stopped`), everywhere: the downloads list, the cache policy, keep, seeding, pause and play. Starting a torrent that is already running or still checking does nothing (`run`).
