#!/usr/bin/env bash
# Formats, lints and runs the CLI. Everything also goes to check.log,
# so the output can be read back without copy-pasting.
cd "$(dirname "$0")/.." || exit 1
{
  echo "== $(date '+%Y-%m-%d %H:%M:%S')"
  echo "==> fmt"
  cargo fmt --all
  echo "==> clippy"
  cargo clippy --workspace --all-targets --color never -- -D warnings
  echo "==> run"
  cargo run -q --color never -p duckly-cli
  echo "==> done (exit $?)"
} 2>&1 | tee check.log
