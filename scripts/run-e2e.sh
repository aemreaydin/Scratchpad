#!/usr/bin/env bash
set -euo pipefail

LIVE=0
BENCH=0
for arg in "$@"; do
  case "$arg" in
    --live) LIVE=1 ;;
    --bench) BENCH=1 ;;
    *) echo "Unknown flag: $arg" >&2; exit 2 ;;
  esac
done

echo "==> Formatting & static guards"
cargo fmt --check
if command -v pwsh >/dev/null 2>&1; then
  pwsh -NoProfile -File scripts/release-ops.ps1 -Action ui-guard
  pwsh -NoProfile -File scripts/check-network-isolation.ps1
else
  echo "WARN: pwsh not found; skipping PowerShell static guards" >&2
fi

echo "==> Clippy (default + driver feature)"
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo clippy -p scratchpad-app --features driver --all-targets --locked -- -D warnings

echo "==> Tier 1 E2E & workspace tests"
cargo test --workspace --locked

if [[ "$LIVE" -eq 1 ]]; then
  echo "==> Tier 2 live driver E2E"
  cargo test -p scratchpad-app --features driver --test e2e_driver --locked -- --nocapture
fi

if [[ "$BENCH" -eq 1 ]]; then
  echo "==> Live GUI/font/latency benchmark"
  cargo run --release --bin scratchpad -- --bench-latency
fi
