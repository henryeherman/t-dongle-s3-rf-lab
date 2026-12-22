#!/usr/bin/env bash
# Serve the standalone Web Serial Studio locally (Chrome/ChromeOS/Edge allow
# Web Serial on localhost and any HTTPS origin). Auto-picks a free port if the
# requested port (default 8080) is already in use.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)"
START_PORT="${1:-8080}"

PORT="$(python3 - "${START_PORT}" <<'PY'
import socket, sys
start = int(sys.argv[1])
for p in range(start, start + 50):
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        try:
            s.bind(("127.0.0.1", p))
            print(p)
            raise SystemExit(0)
        except OSError:
            continue
raise SystemExit("No free port found")
PY
)"

echo "Serving T-Dongle S3 Web Serial Studio at http://localhost:${PORT}/"
exec python3 -m http.server "${PORT}" --bind 127.0.0.1 --directory "${SCRIPT_DIR}"
