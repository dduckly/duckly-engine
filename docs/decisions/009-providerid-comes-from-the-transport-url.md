# 009: ProviderId comes from the transport URL

- **Status:** accepted
- **Context:** `to_descriptor` cannot know the URL; the id must be stable across machines.
- **Decision:** `provider_id(url)` = `stremio:` + 8 hex digits of FNV-1a of the URL, computed in the factory and passed in.
- **Consequences:** Reinstalling the same URL gives the same id; a different config (URL) is a different provider.
