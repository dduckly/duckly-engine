#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

echo "==> fmt"
cargo fmt --all -- --check

echo "==> clippy"
cargo clippy --workspace --all-targets -- -D warnings

echo "==> test"
# The swarm tests must run here, not skip (they skip only without IPv6).
DUCKLY_REQUIRE_SWARM="${DUCKLY_REQUIRE_SWARM:-1}" cargo test --workspace

echo "==> doc"
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps
echo "==> deny"
if command -v cargo-deny >/dev/null 2>&1; then
  cargo deny check
else
  echo "cargo-deny not installed, skipped (cargo install cargo-deny)"
fi
