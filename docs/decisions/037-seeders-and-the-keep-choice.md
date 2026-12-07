# 037: Seeders in ranking; the keep choice travels with the playback

- **Status:** accepted (steps T6 and T8 of `duckly-torrent.md`, first part)
- **Context:** Torrent addons write the number of seeders in the stream title (`👤 152`). A torrent without seeders cannot play. The user also decides, per playback, whether a downloaded file is kept after watching (decision D8: not kept by default).
- **Decision:**
  - `StreamAttrs.seeders: Option<u32>` (serde default, so older data still reads). The default parser reads `👤 N`, `Seeders: N` and `seeds N`.
  - `SeedersScorer`, for torrent sources only: 0 seeders −100 ("no seeders"), 1-4 −30, 5-49 nothing, 50-499 +10, 500+ +15. Each with its reason.
  - `Command::PreparePlayback { keep }` (serde default `false`, so older clients still work), `EngineHandle::prepare_playback_with(stream, video, keep)`, `Effect::Resolve { keep }` and `ResolveCtx.keep`. The core passes `keep` only for torrent sources; for a direct URL nothing is downloaded, so it is always `false`.
  - `RankedStream.can_keep` is true for playable torrent streams, so front ends show the choice only there. CLI: `play ... --keep`.
- **Consequences:** The torrent backend receives the choice with every resolve; pinning, background completion, seeding and the downloads list (store migration 3) come with the librqbit adapter, which owns the files.
