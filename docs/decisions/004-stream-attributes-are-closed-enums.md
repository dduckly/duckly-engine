# 004: Stream attributes are closed enums

- **Status:** accepted
- **Context:** Resolution, codec, HDR and source kind are extracted by us, not declared by addons.
- **Decision:** `Resolution`, `Codec`, `Hdr`, `SourceKind` are `#[non_exhaustive]` enums; raw texts are kept beside them.
- **Consequences:** Scorers can compare them; new values need a release (non_exhaustive keeps that non-breaking).
