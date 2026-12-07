# 017: Stream scores are integers

- **Status:** accepted
- **Context:** The spec uses `f32` scores.
- **Decision:** `i32` points per reason.
- **Consequences:** Exact sums and `Eq`, deterministic ordering.
