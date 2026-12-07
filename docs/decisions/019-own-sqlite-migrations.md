# 019: Own SQLite migrations

- **Status:** accepted
- **Context:** `rusqlite_migration` must match the exact `rusqlite` version, which makes upgrades brittle.
- **Decision:** Ordered SQL steps, `PRAGMA user_version` records the last applied one; each step in a transaction.
- **Consequences:** Never edit a shipped step; add a new one.
