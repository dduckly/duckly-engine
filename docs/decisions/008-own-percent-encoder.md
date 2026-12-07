# 008: Own percent-encoder

- **Status:** accepted
- **Context:** Extras must be encoded exactly as the spec says; `percent-encoding` is not on the allowlist.
- **Decision:** Everything but `A-Z a-z 0-9 - . _ ~` is `%XX`; `:` is kept in path segments.
- **Consequences:** Ten lines, fully covered by tests.
