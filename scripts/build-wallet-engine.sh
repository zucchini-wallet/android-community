#!/usr/bin/env bash
set -euo pipefail
if [[ $# -lt 1 || $# -gt 2 || "$1" != /* ]]; then
  echo "Usage: build-wallet-engine.sh <absolute JNI output directory> [staging|production]" >&2
  exit 2
fi
output="$1"
environment="${2:-production}"
repo="$(cd "$(dirname "$0")/.." && pwd)"
cd "$repo/native"
python3 shared/scripts/verify-upgrade-fixtures.py
python3 shared/scripts/verify-nu8-protocol.py
case "$environment" in
  staging) profile=release; set -- --features near-intents-testing-pilot ;;
  production) profile=android-production; set -- ;;
  *) echo "Unknown wallet environment" >&2; exit 2 ;;
esac
export CARGO_TARGET_DIR="$repo/build/wallet-engine"
# Append to the target flags so the consensus cfg and 16 KB alignment stay intact.
if [[ -n "${RUSTFLAGS:-}" || -n "${CARGO_ENCODED_RUSTFLAGS:-}" ]]; then
  echo "Unset global Rust flags so Android build and privacy settings apply." >&2
  exit 2
fi
mapping="$(python3 "$repo/scripts/android-build-paths.py" flags)"
cargo +1.99.1 ndk -P 28 -t arm64-v8a -t x86_64 -o "$output" build --config "$mapping" -p zucchini-android --locked --profile "$profile" "$@"
python3 "$repo/scripts/android-build-paths.py" check "$output"
