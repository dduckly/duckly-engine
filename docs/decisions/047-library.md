# 047: Library of saved titles

- **Status:** accepted (app request 2, 2026-12-08).
- **Context:** The app's Library tabs (Movies, Series) and the "+ Add to library" button need a saved list of titles. Like preferences (decision 045), the library belongs to the user, so a future server keeps it per profile.
- **Decision:**
  - `LibraryItem { media, title, poster, added_at }` in `duckly-model`.
  - `Command::LibraryAdd(MediaRef)` / `Command::LibraryRemove(MediaRef)`; `EngineHandle::library_add` / `library_remove`. The client sends only the title's id: the core names it from what it has loaded (open details first, then a home row, shelf or search result) and falls back to the id with no poster. Adding a saved title again, or removing one that is not saved, does nothing.
  - `QueryKind::Library` → `View::Library(LibraryView { items })`, most recently added first; `EngineHandle::library()`. Movies and series are told apart by `media.content_type` in the client.
  - The engine stamps `added_at` (Unix ms) when it saves, as for progress (decision 043); the core keeps only the order.
  - Storage: store migration 5 adds `library (profile, media_type, media_id, title, poster, added_at, seq)` with profile `default`; `seq` keeps the order of adding. `StoreSnapshot.library` comes newest first.
  - CLI: `library`, `library add|remove <type> <id>`.
- **Consequences:** The name and poster are copied when the title is added and do not follow later changes in the addon. A title added from a place the engine has nothing loaded for shows its id until it is removed and added again with its details open. `MetaView` does not carry an "in library" flag; the client checks the library view.
