# 018: Core dev-dependencies for tests

- **Status:** accepted
- **Context:** Testing `Resolved::Bytes` needs a fake `ByteSource`.
- **Decision:** `async-trait` and `bytes` are dev-dependencies of the core only.
- **Consequences:** Nothing ships; the layering test checks normal dependencies.
