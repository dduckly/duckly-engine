# 012: Unsupported::NeedsResolver carries a text label

- **Status:** accepted
- **Context:** The spec names a `StreamKind` type it never defines.
- **Decision:** `NeedsResolver { kind: String }` using `StreamSource::label()` (`torrent`, `youtube`, `unknown`).
- **Consequences:** Open for future resolvers without changing the type.
