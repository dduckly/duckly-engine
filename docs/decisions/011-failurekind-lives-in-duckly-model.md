# 011: FailureKind lives in duckly-model

- **Status:** accepted
- **Context:** `duckly-protocol` must serialize failures but may not depend on `duckly-ports`.
- **Decision:** `FailureKind` and its parts are model types; ports keep `ProviderError` and `TransportError`.
- **Consequences:** Protocol and ports share one failure vocabulary.
