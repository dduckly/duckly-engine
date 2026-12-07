# 039: Torrent lifetime and the cache cap

- **Status:** accepted (step T7 of `duckly-torrent.md`; user decisions D2, D3)
- **Context:** After decision 038 a torrent kept running until the engine stopped, and its data stayed forever.
- **Decision:**
  - A pure function `plan(uses, now, policy)` decides; `LibrqbitBackend` reports and carries out. Each torrent is described by open streams, last use, paused, bytes on disk and kept.
  - A cached (not kept) torrent with no open stream is **paused** once the grace period is over (default 5 min). Its data stays, so playing it again only resumes it.
  - While cached torrents take more than the cap (default 10 GiB) on disk, the **least recently used idle** ones are **deleted with their data**. A torrent being streamed or still in its grace period is never deleted, and kept torrents neither count towards the cap nor are paused or deleted.
  - Open streams are counted with an RAII guard inside the file source, so a closed gateway session (or a dropped source) is what marks a torrent idle.
  - The policy runs every 30 s on a task that ends with the backend. Dropping the backend (engine shutdown) cancels the librqbit session.
  - `Options.torrent.cache` sets the grace period and the cap.
- **Consequences:** The kept set is in memory until T8 stores it (with session persistence, so kept torrents resume seeding after a restart). Real-swarm tests cover streaming with seeking, pause after the grace period and resume on replay, deletion over the cap, and that a kept torrent stays.
