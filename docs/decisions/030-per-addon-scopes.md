# 030: Per-addon scopes

- **Status:** accepted
- **Context:** Users want an addon only for catalogs, or only for subtitles, without uninstalling it.
- **Decision:** `StoredProvider.scopes: Option<Vec<ResourceKind>>` (`None` = everything the manifest offers). Routing checks scopes after `enabled`; a request outside the scopes shows as `Skipped(Policy)`. Stored as JSON in a new `providers.scopes` column (migration 2); an unreadable value falls back to `None`.
- **Consequences:** Scopes can only narrow what the manifest declares, never widen it.
