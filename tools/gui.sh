#!/usr/bin/env bash
# Build (if needed) and launch the native Rust T-Dongle S3 Studio GUI.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)"
GUI_DIR="$(cd "${SCRIPT_DIR}/../gui" && pwd)"

cd "${GUI_DIR}"
exec cargo run --release -- "$@"
