# 010: Image and subtitle URLs: http(s) only inside the adapter

- **Status:** accepted
- **Context:** The parsers run before the `UrlVetter` exists in the pipeline.
- **Decision:** Parsers keep only `http`/`https` image and subtitle URLs and warn about others.
- **Consequences:** Matches the vetter's `Media` rule for remote addons; `file:` for local addons is not supported yet.
