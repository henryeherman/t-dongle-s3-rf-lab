#!/usr/bin/env bash
# Serve the standalone Web Serial Studio locally on http://localhost:8080
# (Chrome/ChromeOS/Edge allow Web Serial on localhost and any HTTPS origin).
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)"
PORT="${1:-8080}"
echo "Serving T-Dongle S3 Web Serial Studio at http://localhost:${PORT}/"
exec python3 -m http.server "${PORT}" --bind 127.0.0.1 --directory "${SCRIPT_DIR}"
