# 051: Trailers

- **Status:** accepted (app request, 2026-12-09).
- **Context:** The detail screen has a Trailer button. Stremio metas carry trailers in two shapes: `trailerStreams: [{ title, ytId }]` (newer) and `trailers: [{ source, type }]` (older, `type` is `Trailer` or `Clip`).
- **Decision:**
  - `MediaDetails.trailers: Vec<Trailer>` (`#[serde(default)]`), `Trailer { title, youtube_id, url }`.
  - Only YouTube ids are accepted: exactly 11 characters of `A-Z a-z 0-9 _ -`. The engine builds the URL itself (`https://www.youtube.com/watch?v=<id>`), so an addon cannot put any other link behind the button. Bad ids are dropped with a parse warning.
  - `trailerStreams` first, then `trailers` of type `Trailer` or without a type; clips are skipped; repeats are dropped; at most 10.
  - The client opens the URL in the browser (or hands it to a player that plays YouTube links). The engine does not fetch it.
  - CLI `meta` prints the trailers.
- **Consequences:** Trailers hosted elsewhere are not shown. The age rating asked for together with trailers stays out until an addon is seen to send one.
