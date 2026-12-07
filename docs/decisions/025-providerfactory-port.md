# 025: ProviderFactory port

- **Status:** accepted
- **Context:** The engine must probe manifests and build providers without knowing Stremio.
- **Decision:** `ProviderFactory { probe, build }` in ports; `StremioFactory` implements it.
- **Consequences:** Other sources plug in with their own factory.
