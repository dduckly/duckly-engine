# 021: Answer cache is in memory

- **Status:** accepted
- **Context:** The spec plans a disk `cache.db`.
- **Decision:** The `Cached` decorator keeps answers in memory with stale-if-error; no HTTP cache headers yet.
- **Consequences:** Restarts start cold; a disk cache can replace it behind the same decorator.
