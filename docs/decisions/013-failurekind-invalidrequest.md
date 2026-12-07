# 013: FailureKind::InvalidRequest

- **Status:** accepted
- **Context:** A request we cannot build (missing required extra) is our fault, not the provider's.
- **Decision:** New variant `InvalidRequest { path }`; `counts_against_health()` is false.
- **Consequences:** The breaker never punishes a provider for our mistakes.
