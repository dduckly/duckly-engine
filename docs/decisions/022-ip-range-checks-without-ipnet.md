# 022: IP range checks without ipnet

- **Status:** accepted
- **Context:** Blocked ranges are a fixed list.
- **Decision:** Masks computed on `u32`/`u128` in about ten lines.
- **Consequences:** No dependency; `ipnet` stays allowed.
