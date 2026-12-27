#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
MODE="${1:-full}"

run_step() {
  printf 'preflight: %s\n' "$*" >&2
  "$@"
}

case "$MODE" in
  fast)
    cd "$ROOT_DIR"
    run_step cargo fmt --check
    ;;
  full)
    cd "$ROOT_DIR"
    run_step cargo fmt --check
    run_step cargo xtask check
    run_step cargo test -p xtask
    run_step cargo clippy --all-targets -- -D warnings
    if [[ "${CI:-}" == "true" ]]; then
      run_step cargo test
    else
      run_step cargo test -- --skip cli::version::tests::run
    fi
    run_step cargo test -p mars-schema
    run_step cargo build --release
    run_step scripts/check-atlas.sh
    ;;
  *)
    printf 'Usage: preflight.sh [fast|full]\n' >&2
    exit 1
    ;;
esac
