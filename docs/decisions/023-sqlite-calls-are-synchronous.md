# 023: SQLite calls are synchronous

- **Status:** accepted
- **Context:** `spawn_blocking` would need extra tokio features in the store.
- **Decision:** Each call is one small statement, run inside the async method; the engine calls the store from one writer task.
- **Consequences:** Fine for this scale; move to `spawn_blocking` if writes grow.
