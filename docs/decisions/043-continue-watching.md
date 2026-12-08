# 043: Continue watching

- **Status:** accepted (first item of the app's engine requests, 2026-12-08).
- **Context:** The engine already saves progress per video (`PlayerReport`, `MarkWatched`, `Playback.start_at`), but no view returned it, and a saved row held only the video id and the position. A "Continue watching" row needs the item to open, a title and a poster without a meta request per card, and an order by recency. The core has no wall clock.
- **Decision:**
  - `Progress` (ports) gains `media`, `title`, `video_title`, `poster` and `updated_at`, all optional. `Progress::new(video)` builds an empty one.
  - When a playback becomes ready, the core fills them from the open details of the item (`QueryData::Meta`); without open details, the item is taken from the Stremio id convention `<item>:<season>:<episode>` and the title stays empty. The progress is saved right then (`UpsertProgress`).
  - Saving keeps what is known: a `None` field does not overwrite a saved value (`COALESCE` in SQLite, the same in `MemoryStore`). Store migration 3 adds the columns to `progress`; old rows read back with the new fields empty.
  - **Time:** the engine stamps `updated_at` (Unix milliseconds) on every `UpsertProgress` before the store writes it. The core only keeps an order: at startup loaded progress is ranked by `updated_at`, and every playback start or position report moves its video to the front.
  - New query `QueryKind::Continue` → `View::Continue(ContinueView { items })`. One `ContinueItem { media, video, title, video_title, poster, position_ms, duration_ms }` per item: its most recently watched video that has a position above 0 and is not watched. At most 20 items. `title` falls back to the item id. There is no `updated_at` in the view: within a session the order is newer than the saved time.
  - `EngineHandle::continue_watching()`, CLI `continue`.
- **Consequences:** The list fills only when a player reports positions; the app gets them from mpv/IINA over IPC. Videos started before this change show up right away, with the item id as their title and no poster, until they are played again with their details open. Removing an item from the list is `MarkWatched`; a separate "hide" is left for later.
