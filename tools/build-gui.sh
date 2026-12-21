#!/usr/bin/env bash
# Build, test, launch, or send --ctl commands to T-Dongle S3 Studio (Rust GUI).
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)"
GUI_DIR="${SCRIPT_DIR}/../gui"
GUI_BIN="${GUI_DIR}/target/release/tdongle-gui"

case "${1:-build}" in
  build)
    cd "${GUI_DIR}"
    cargo test
    cargo build --release
    ;;
  run)
    shift || true
    if [[ ! -x "${GUI_BIN}" ]]; then
      (cd "${GUI_DIR}" && cargo build --release)
    fi
    exec "${GUI_BIN}" "$@"
    ;;
  probe)
    shift || true
    (cd "${GUI_DIR}" && cargo build --release)
    exec "${GUI_BIN}" --probe "$@"
    ;;
  ctl)
    shift || true
    exec "${GUI_BIN}" --ctl "$@"
    ;;
  lab)
    shift || true
    WS_DIR="$(cd "${SCRIPT_DIR}/../.." && pwd)"
    PY="${WS_DIR}/.venv/bin/python"
    [[ -x "${PY}" ]] || PY="python3"
    exec "${PY}" "${SCRIPT_DIR}/guided_labs.py" "$@"
    ;;
  *)
    echo "Usage: $(basename "$0") [build|run|probe|ctl <cmd...>|lab <tour|wifi|sdr>]" >&2
    exit 2
    ;;
esac
