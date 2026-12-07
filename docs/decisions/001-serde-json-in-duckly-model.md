# 001: serde_json in duckly-model

- **Status:** accepted
- **Context:** `StreamSource::Unknown` must keep an unknown stream shape losslessly; the spec allows only `serde` and `url` in the model.
- **Decision:** `duckly-model` depends on `serde_json` and stores the raw `serde_json::Value`.
- **Consequences:** One more dependency in the innermost crate. Alternative (raw JSON `String`) would lose structure for diagnostics.
