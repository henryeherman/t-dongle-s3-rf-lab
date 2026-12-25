#!/usr/bin/env bash
# Run Rust Studio unit tests, Web Studio mock-serial tests, and either:
#   --mock  : hardware-free PTY MockDongle integration tests (SDR2 + RF Lab RPC)
#   default : live Pigweed RPC + SD streaming benchmark tests against real hardware
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)"
APP_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
WS_DIR="$(cd "${APP_DIR}/.." && pwd)"

PYTEST="${WS_DIR}/.venv/bin/pytest"
[[ -x "${PYTEST}" ]] || PYTEST="pytest"

echo "==> Running Rust Studio unit tests..."
(cd "${APP_DIR}/gui" && cargo test)

if command -v node >/dev/null 2>&1; then
  echo "==> Running Web Studio mock-serial unit tests..."
  (cd "${APP_DIR}" && node --test web-studio/test/tdongle_webserial.test.mjs)
fi

if [[ "${1:-}" == "--mock" ]]; then
  shift
  echo "==> Running hardware-free PTY MockDongle tests..."
  exec "${PYTEST}" -v "${SCRIPT_DIR}/test_mock_dongle.py" "$@"
fi

echo "==> Running live Pigweed RPC + SD streaming benchmark tests..."
exec "${PYTEST}" -s -v "${SCRIPT_DIR}/test_rpc.py" "$@"
