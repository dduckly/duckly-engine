# 003: Catalog with required search and another required extra is NeedsInput

- **Status:** accepted
- **Context:** Role rules do not cover a catalog where `search` and e.g. `genre` are both required.
- **Decision:** Any required extra other than `search` makes the catalog `NeedsInput`.
- **Consequences:** Search never sends a request it cannot complete; such catalogs appear only in discover.
