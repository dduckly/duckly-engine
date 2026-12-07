# 029: Manifests are refreshed daily

- **Status:** accepted
- **Context:** Addons change their catalogs and resources; a manifest fetched once at install goes stale.
- **Decision:** The core arms `TimerId::Refresh` (`Config::refresh_every`, 24 h) when at least one addon is installed and re-probes every addon when it fires. `RefreshAddon` does it for one addon on demand. A changed manifest is saved and the provider rebuilt; id, `is_local`, scopes and the hash permission are kept. Changes and failures are reported as `AddonWarning`; a failed refresh keeps the old manifest.
- **Consequences:** No background work when nothing is installed; a broken addon server never removes an installed addon.
