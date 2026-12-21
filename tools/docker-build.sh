#!/usr/bin/env bash
# Wrapper to bootstrap, build, or flash the T-Dongle S3 firmware inside Docker
# without installing Zephyr SDK or Python dependencies on the host.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)"
APP_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
APP_NAME="$(basename "${APP_DIR}")"
WORKSPACE_DIR="$(cd "${APP_DIR}/.." && pwd)"

IMAGE_NAME="${TDONGLE_DOCKER_IMAGE:-tdongle-s3-builder:latest}"
BUILD_DIR="build-docker"
PRISTINE="auto"
DO_INIT=0
DO_BUILD=1
DO_FLASH=0
DO_SHELL=0
REBUILD_IMAGE=0
PORT="${TDONGLE_PORT:-}"

usage() {
  cat <<EOF
Usage: $(basename "$0") [options] [-- <custom command>]

Builds (and optionally initializes or flashes) the T-Dongle S3 firmware inside
the '${IMAGE_NAME}' Docker container, preserving your host UID/GID on files.

Options:
      --init           Initialize west workspace inside Docker (west init/update/blobs)
  -d, --build-dir <d>  Build output directory relative to workspace (default: ${BUILD_DIR})
  -P, --pristine       Force pristine build (west build -p always)
      --flash          Flash the built firmware to the connected T-Dongle S3
  -p, --port <dev>     Serial port for --flash (default: auto-detect Espressif USB-JTAG)
      --rebuild-image  Force rebuilding the Docker image from app/Dockerfile
      --shell          Drop into an interactive bash shell inside the build container
  -h, --help           Show this help message

Examples:
  $(basename "$0") --init        # Bootstrap a fresh workspace from scratch using Docker
  $(basename "$0")               # Incremental firmware build -> ${BUILD_DIR}/zephyr/zephyr.bin
  $(basename "$0") -P --flash    # Clean build and flash via Docker
  $(basename "$0") --shell       # Interactive container shell with SDK & venv active
EOF
}

CUSTOM_CMD=()
while [[ $# -gt 0 ]]; do
  case "$1" in
    --init)
      DO_INIT=1
      shift
      ;;
    -d|--build-dir)
      [[ $# -ge 2 ]] || { echo "Error: $1 requires an argument" >&2; exit 2; }
      BUILD_DIR="$2"
      shift 2
      ;;
    -P|--pristine)
      PRISTINE="always"
      shift
      ;;
    --flash)
      DO_FLASH=1
      shift
      ;;
    -p|--port)
      [[ $# -ge 2 ]] || { echo "Error: $1 requires an argument" >&2; exit 2; }
      PORT="$2"
      shift 2
      ;;
    --rebuild-image)
      REBUILD_IMAGE=1
      shift
      ;;
    --shell)
      DO_SHELL=1
      DO_BUILD=0
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    --)
      shift
      CUSTOM_CMD=("$@")
      DO_BUILD=0
      break
      ;;
    *)
      echo "Unknown option: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

if ! command -v docker >/dev/null 2>&1; then
  echo "Error: docker is not installed or not in PATH." >&2
  exit 1
fi

if (( REBUILD_IMAGE )) || ! docker image inspect "${IMAGE_NAME}" >/dev/null 2>&1; then
  echo "==> Building Docker image ${IMAGE_NAME}..."
  docker build -t "${IMAGE_NAME}" -f "${APP_DIR}/Dockerfile" "${APP_DIR}"
fi

DOCKER_ARGS=(
  --rm
  -u "$(id -u):$(id -g)"
  -v "${WORKSPACE_DIR}:/workspace"
  -w /workspace
  -e "HOME=/tmp/tdongle-home"
  -e "CCACHE_DIR=/workspace/.ccache-docker"
)

if (( DO_SHELL )); then
  exec docker run -it "${DOCKER_ARGS[@]}" "${IMAGE_NAME}" bash -lc \
    'mkdir -p "$HOME" "$CCACHE_DIR"; exec bash'
fi

if [[ ${#CUSTOM_CMD[@]} -gt 0 ]]; then
  exec docker run -it "${DOCKER_ARGS[@]}" "${IMAGE_NAME}" "${CUSTOM_CMD[@]}"
fi

# Resolve serial device if flashing inside Docker.
FLASH_DEV=""
if (( DO_FLASH )); then
  if [[ -n "${PORT}" ]]; then
    FLASH_DEV="${PORT}"
  else
    shopt -s nullglob
    matches=(/dev/serial/by-id/usb-Espressif_USB_JTAG*)
    shopt -u nullglob
    if [[ ${#matches[@]} -eq 0 ]]; then
      echo "Error: T-Dongle S3 USB-JTAG port not found (pass -p /dev/ttyACM*)." >&2
      exit 1
    fi
    FLASH_DEV="$(readlink -f "${matches[0]}")"
  fi
  DEV_GID="$(stat -c '%g' "${FLASH_DEV}")"
  DOCKER_ARGS+=(--device "${FLASH_DEV}:${FLASH_DEV}" --group-add "${DEV_GID}")
fi

INNER_SCRIPT="set -euo pipefail; mkdir -p \"\$HOME\" \"\$CCACHE_DIR\";"

if (( DO_INIT )); then
  INNER_SCRIPT+="
if [ ! -d /workspace/.west ]; then
  echo '==> Initializing west workspace from ${APP_NAME}/west.yml...'
  west init -l /workspace/${APP_NAME}
fi
echo '==> Fetching Zephyr v4.5.1, allowlisted modules, and Pigweed...'
west update --narrow -o=--depth=1
west zephyr-export
echo '==> Fetching Espressif Wi-Fi/BLE binary blobs...'
west blobs fetch hal_espressif
"
fi

if (( DO_BUILD )); then
  INNER_SCRIPT+="
echo '==> Building firmware with MCUboot sysbuild inside Docker (${BUILD_DIR}, pristine=${PRISTINE})...'
west build --sysbuild -b tdongle_s3/esp32s3/procpu -d '${BUILD_DIR}' -p '${PRISTINE}' '${APP_NAME}'
"
fi

if (( DO_FLASH )); then
  INNER_SCRIPT+="
echo '==> Flashing T-Dongle S3 (MCUboot + app) on ${FLASH_DEV}...'
west flash -d '${BUILD_DIR}' --skip-rebuild --esp-device '${FLASH_DEV}'
"
fi

docker run "${DOCKER_ARGS[@]}" "${IMAGE_NAME}" bash -lc "${INNER_SCRIPT}"
