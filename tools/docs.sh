#!/usr/bin/env bash
# Serves the interactive T-Dongle S3 RF & Wireless PHY Lab webpage locally
# and opens it in your default browser (avoids file:// restrictions).
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)"
DOCS_DIR="$(cd "${SCRIPT_DIR}/../docs" && pwd)"
PORT="${1:-8787}"
URL="http://127.0.0.1:${PORT}/"

echo "==> Serving T-Dongle S3 Interactive RF Lab at ${URL}"
echo "    Press Ctrl+C to stop."

(
  sleep 0.5
  if command -v xdg-open >/dev/null 2>&1; then
    xdg-open "${URL}" >/dev/null 2>&1 || true
  elif command -v open >/dev/null 2>&1; then
    open "${URL}" >/dev/null 2>&1 || true
  fi
) &

cd "${DOCS_DIR}"
exec python3 -m http.server "${PORT}" --bind 127.0.0.1
