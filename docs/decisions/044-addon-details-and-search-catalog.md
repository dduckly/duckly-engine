# 044: What an addon offers, and where a search hit came from

- **Status:** accepted (items 3 and 4 of the app's engine requests, 2026-12-08).
- **Context:** The app's addon cards show a description, a logo, what an addon serves, its catalogs and a "Configure first" button; search results are grouped as "Addon · Catalog". The descriptor already had capabilities, catalogs and the configuration flags, but `AddonView` did not pass them on, the manifest's `logo` was kept only as an unknown field, and a `SearchHit` did not say which catalog it came from.
- **Decision:**
  - `ProviderDescriptor` gains `description` and `logo` (`#[serde(default)]`, so descriptors saved before load as `None`). The Stremio adapter fills them from the manifest: blank descriptions are dropped; the logo must be an http/https URL, and a logo that is not text is a parse warning, not a failed manifest. The engine vets the logo again when the app loads it through `fetch_image`.
  - A manifest refresh that only changes the description or logo is saved without an `AddonWarning`, so the first refresh after this change does not warn about every addon.
  - `AddonView` gains `description`, `logo`, `resources` (manifest order, no repeats; catalogs count as `Catalog`), `types`, `catalogs` (the model's `CatalogDescriptor`, whose `role` tells which ones are Home rows), `configurable`, `configuration_required` and `configure_url`.
  - `configure_url` is the manifest URL with `/manifest.json` replaced by `/configure` (the Stremio convention, spec 14.7 VERIFY), only when the addon says it is configurable. It carries the same token as the manifest URL: the app opens it in the browser and never logs it; the CLI does not print it.
  - `SearchHit` gains `catalog_id` and `catalog_name` of the entry shown (the best provider's). `rank_hits` takes `SearchList { catalog_id, catalog_name, items }` instead of bare slices.
- **Consequences:** Installed addons get their description and logo on the next manifest refresh (daily, or `RefreshAddon`). The view carries the addon's secret token in `configure_url`; it is as sensitive as the stored manifest URL.
