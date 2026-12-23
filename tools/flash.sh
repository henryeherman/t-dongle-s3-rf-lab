#!/usr/bin/env bash
# Build and flash the T-Dongle S3 Zephyr + Pigweed firmware.
# Works from any directory — automatically activates .venv, configures
# ZEPHYR_SDK_INSTALL_DIR / PW_ROOT, and auto-detects the Espressif USB-JTAG port.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)"
APP_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
APP_NAME="$(basename "${APP_DIR}")"
WORKSPACE_DIR="$(cd "${APP_DIR}/.." && pwd)"

DO_BUILD=1
DO_FLASH=1
DO_BOOTROM=0
DO_TEST=0
PRISTINE="auto"
BUILD_DIR="build"
PORT="${TDONGLE_PORT:-}"

usage() {
  cat <<EOF
Usage: $(basename "$0") [options]

Options:
  -p, --port <dev>       Serial port (default: auto-detect Espressif USB-JTAG or \$TDONGLE_PORT)
  -d, --build-dir <dir>  Build directory relative to workspace (default: ${BUILD_DIR})
  -n, --no-build         Flash existing build without rebuilding
  -b, --build-only       Build firmware only (do not flash)
  -P, --pristine         Force a pristine rebuild (west build -p always)
      --bootrom          Trigger RebootToBootloader RPC before flashing
  -t, --test             Run live hardware pytest suite after flashing
  -h, --help             Show this help message

Examples:
  $(basename "$0")                     # Build and flash (auto-detect port)
  $(basename "$0") -n                  # Flash last build immediately
  $(basename "$0") -n -d build-docker  # Flash firmware built by docker-build.sh
  $(basename "$0") -P -t               # Pristine rebuild, flash, and run pytest
  $(basename "$0") --bootrom           # Enter ROM download mode over RPC, then flash
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    -p|--port)
      [[ $# -ge 2 ]] || { echo "Error: $1 requires an argument" >&2; exit 2; }
      PORT="$2"
      shift 2
      ;;
    -d|--build-dir)
      [[ $# -ge 2 ]] || { echo "Error: $1 requires an argument" >&2; exit 2; }
      BUILD_DIR="$2"
      shift 2
      ;;
    -n|--no-build)
      DO_BUILD=0
      shift
      ;;
    -b|--build-only)
      DO_FLASH=0
      shift
      ;;
    -P|--pristine)
      PRISTINE="always"
      shift
      ;;
    --bootrom)
      DO_BOOTROM=1
      shift
      ;;
    -t|--test)
      DO_TEST=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

detect_port() {
  if [[ -n "$PORT" ]]; then
    echo "$PORT"
    return 0
  fi
  local matches=()
  shopt -s nullglob
  matches=(/dev/serial/by-id/usb-Espressif_USB_JTAG*)
  shopt -u nullglob
  if [[ ${#matches[@]} -gt 0 ]]; then
    readlink -f "${matches[0]}"
    return 0
  fi
  return 1
}

wait_for_port() {
  local timeout_s="${1:-8}"
  local deadline=$((SECONDS + timeout_s))
  local dev=""
  while (( SECONDS < deadline )); do
    if dev="$(detect_port)" && [[ -r "$dev" && -w "$dev" ]]; then
      echo "$dev"
      return 0
    fi
    sleep 0.2
  done
  return 1
}

if [[ ! -f "${WORKSPACE_DIR}/.venv/bin/activate" ]]; then
  echo "Error: virtualenv not found at ${WORKSPACE_DIR}/.venv" >&2
  exit 1
fi

# shellcheck disable=SC1091
source "${WORKSPACE_DIR}/.venv/bin/activate"

export ZEPHYR_SDK_INSTALL_DIR="${ZEPHYR_SDK_INSTALL_DIR:-${HOME}/zephyr-sdk-1.0.0}"
export PW_ROOT="${PW_ROOT:-${WORKSPACE_DIR}/modules/lib/pigweed}"
export PW_PIGWEED_CIPD_INSTALL_DIR="${PW_PIGWEED_CIPD_INSTALL_DIR:-${WORKSPACE_DIR}/.venv}"

cd "${WORKSPACE_DIR}"

if (( DO_BUILD )); then
  echo "==> Building firmware with MCUboot sysbuild (${BUILD_DIR}, pristine=${PRISTINE})..."
  west build --sysbuild -b tdongle_s3/esp32s3/procpu -d "${BUILD_DIR}" -p "${PRISTINE}" "${APP_NAME}"
fi

if (( DO_FLASH )); then
  if (( DO_BOOTROM )); then
    echo "==> Triggering ROM download mode via Pigweed RPC..."
    python3 "${APP_DIR}/tools/console.py" ${PORT:+--port "$PORT"} --bootrom
    sleep 1.0
  fi

  if ! DEV="$(wait_for_port 8)"; then
    echo "Error: T-Dongle S3 USB-JTAG port not found (check connection or pass -p /dev/ttyACM*)." >&2
    exit 1
  fi

  echo "==> Flashing T-Dongle S3 on ${DEV} from ${BUILD_DIR}..."
  west flash -d "${BUILD_DIR}" --no-rebuild --esp-device "${DEV}"
fi

if (( DO_TEST )); then
  echo "==> Waiting for device to boot..."
  sleep 2.0
  wait_for_port 8 >/dev/null || true
  echo "==> Running live hardware pytest suite..."
  pytest -v "${APP_DIR}/tools/test_rpc.py" ${PORT:+--port "$PORT"}
fi
