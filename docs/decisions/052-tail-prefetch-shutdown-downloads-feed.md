# 052: Tail prefetch, clean shutdown, downloads feed

- **Status:** accepted (app findings, 2026-12-09).
- **Context:**
  - mpv reads the end of a file right after its start (MP4 keeps its index, `moov`, there; MKV its seek table, `Cues`). librqbit fetches the pieces ahead of each stream's position first, so that jump waited for peers and the duration and seeking came late.
  - At exit librqbit warned "error flushing bitv on drop: flusher task is dead": the task that writes which pieces are present was gone when the torrents were dropped, so the next start sometimes checked the files again.
  - The app asked for the downloads list once a second.
- **Decision:**
  - **Tail prefetch:** when a torrent file is opened for playback and the torrent is not complete, a second librqbit stream is placed 8 MiB before the end and read to the end, which makes librqbit fetch those pieces next to the head. Files up to 32 MiB are skipped (the head stream's read-ahead already covers them). The fetch stops when the playback's byte source is dropped, or after 120 s; failing is harmless (the player then fetches the tail itself).
  - **Clean shutdown:** `Downloads::shutdown()` (default: nothing) runs from `Engine::shutdown()` after the actor stops, while the runtime still runs. The librqbit backend calls `Session::stop()`, which pauses every torrent (without saving them as paused, so kept torrents seed again after the next start) and gives the writer a second to finish. Clients must call `Engine::shutdown().await` before the runtime ends.
  - **Downloads feed:** `EngineHandle::watch_downloads() -> DownloadsFeed`. `next().await` gives the list at once, then only when something changed; `current()` reads the latest without waiting; dropping the feed stops it. librqbit reports no events, so the engine checks once a second (`FEED_EVERY`); the client needs no timer.
- **Consequences:** Shutting down takes about a second longer when librqbit is running. The tail prefetch uses one more librqbit stream (blocking permit) per playback while it runs.
