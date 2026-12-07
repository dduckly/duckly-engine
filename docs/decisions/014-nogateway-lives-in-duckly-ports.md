# 014: NoGateway lives in duckly-ports

- **Status:** accepted
- **Context:** The spec puts the null object in the core, but implementing an async trait there needs `async-trait`, which the core may not use.
- **Decision:** `NoGateway` is in ports; the core decides `NeedsGateway` itself from `Resolved::Bytes`.
- **Consequences:** The gateway slot stays; the core stays free of async.
