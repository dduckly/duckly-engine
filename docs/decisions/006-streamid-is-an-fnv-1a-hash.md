# 006: StreamId is an FNV-1a hash

- **Status:** accepted
- **Context:** Stream ids are stored (memory of played streams); `DefaultHasher` may change between Rust versions.
- **Decision:** 64-bit FNV-1a over provider, source and raw name, printed as 16 hex digits.
- **Consequences:** Stable forever; not cryptographic, which is not needed here.
