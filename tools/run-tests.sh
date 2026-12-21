#!/usr/bin/env bash
# Run Rust Studio unit tests and live Pigweed RPC + streaming benchmark tests.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)"
APP_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
WS_DIR="$(cd "${APP_DIR}/.." && pwd)"

PYTEST="${WS_DIR}/.venv/bin/pytest"
[[ -x "${PYTEST}" ]] || PYTEST="pytest"

echo "==> Running Rust Studio unit tests..."
(cd "${APP_DIR}/gui" && cargo test)

echo "==> Running live Pigweed RPC + SD streaming benchmark tests..."
exec "${PYTEST}" -s -v "${SCRIPT_DIR}/test_rpc.py" "$@"
