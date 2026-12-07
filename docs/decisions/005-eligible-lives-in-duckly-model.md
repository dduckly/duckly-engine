# 005: `eligible()` lives in duckly-model

- **Status:** accepted
- **Context:** The spec puts routing in `duckly-stremio`, but the reducer in `duckly-core` must call it and may not depend on the adapter.
- **Decision:** The pure predicate lives in the model; `Disabled` is decided by the reducer, not by `eligible`. Several capability entries for one resource: any match is enough.
- **Consequences:** Core and adapter share one routing rule.
