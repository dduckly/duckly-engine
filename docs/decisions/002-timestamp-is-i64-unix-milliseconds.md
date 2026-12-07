# 002: Timestamp is i64 Unix milliseconds

- **Status:** accepted
- **Context:** The spec uses `Timestamp` without defining it; `chrono` and `time` are not on the allowlist.
- **Decision:** `Timestamp(pub i64)`, milliseconds since the Unix epoch, UTC.
- **Consequences:** Sortable and serializable with no dependency. Formatting for humans is the client's job.
