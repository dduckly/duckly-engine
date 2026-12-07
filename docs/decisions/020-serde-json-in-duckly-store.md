# 020: serde_json in duckly-store

- **Status:** accepted
- **Context:** A `ProviderDescriptor` is a nested value; a table per field would be heavy.
- **Decision:** The descriptor is stored as JSON text; rows that no longer parse are skipped at load.
- **Consequences:** Schema changes of the descriptor need care (serde defaults).
