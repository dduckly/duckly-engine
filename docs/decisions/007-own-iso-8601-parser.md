# 007: Own ISO 8601 parser

- **Status:** accepted
- **Context:** Addons send dates as ISO 8601; no date crate on the allowlist.
- **Decision:** About 50 lines: `YYYY-MM-DD` and `YYYY-MM-DDTHH:MM:SS[.fff][Z]`. Time zone offsets are refused (warning), not guessed.
- **Consequences:** Small and tested; revisit if addons send offsets in practice.
