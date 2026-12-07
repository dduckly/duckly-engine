# 016: AddonOutcome::Failed carries kind and elapsed

- **Status:** accepted
- **Context:** The spec's full `Failure` struct (attempt, hint, request id) has no producer yet.
- **Decision:** `Failed { kind, elapsed }`; diagnostics come from the trace ring buffer.
- **Consequences:** Smaller views; `Failure` can be added when hints exist.
