#!/usr/bin/env bash
# Bootstrap a complete T-Dongle S3 (Zephyr v4.5.1 + Pigweed + ESP32-S3 SDK)
# west workspace from nothing.
#
# Starting from scratch:
#   mkdir -p ~/src/t-dongle && cd ~/src/t-dongle
#   git clone <this-repo-url> app
#   ./app/tools/setup.sh
#
# Safe to re-run — skips already-initialized steps.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)"
APP_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
APP_NAME="$(basename "${APP_DIR}")"
WORKSPACE_DIR="$(cd "${APP_DIR}/.." && pwd)"

ZEPHYR_SDK_VERSION="${ZEPHYR_SDK_VERSION:-1.0.0}"
ZEPHYR_SDK_INSTALL_DIR="${ZEPHYR_SDK_INSTALL_DIR:-${HOME}/zephyr-sdk-${ZEPHYR_SDK_VERSION}}"
TOOLCHAIN="xtensa-espressif_esp32s3_zephyr-elf"

SKIP_SDK=0
SKIP_BLOBS=0
SHALLOW=1
INSTALL_APT=0

usage() {
  cat <<EOF
Usage: $(basename "$0") [options]

Bootstraps the Zephyr + Pigweed west workspace, Python .venv (+ protoc shim),
Espressif Wi-Fi/BLE binary blobs, and Zephyr SDK ${ZEPHYR_SDK_VERSION} (${TOOLCHAIN}).

Options:
      --install-apt   Run apt-get to install Ubuntu/Debian host build packages (requires sudo)
      --skip-sdk      Do not download/install Zephyr SDK (use existing \$ZEPHYR_SDK_INSTALL_DIR)
      --skip-blobs    Do not run 'west blobs fetch hal_espressif'
      --full-history  Clone full git history instead of shallow (--depth=1) west update
  -h, --help          Show this help message

Environment overrides:
  ZEPHYR_SDK_VERSION      Zephyr SDK version (default: ${ZEPHYR_SDK_VERSION})
  ZEPHYR_SDK_INSTALL_DIR  SDK install path (default: ${ZEPHYR_SDK_INSTALL_DIR})
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --install-apt)
      INSTALL_APT=1
      shift
      ;;
    --skip-sdk)
      SKIP_SDK=1
      shift
      ;;
    --skip-blobs)
      SKIP_BLOBS=1
      shift
      ;;
    --full-history)
      SHALLOW=0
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

if [[ "${APP_NAME}" != "app" && ! -d "${WORKSPACE_DIR}/.west" ]]; then
  echo "Warning: west.yml expects this repository to be cloned into a directory named 'app'" >&2
  echo "         (e.g. mkdir t-dongle && git clone <url> t-dongle/app)." >&2
  echo "         Current directory name is '${APP_NAME}'." >&2
fi

if (( INSTALL_APT )); then
  echo "==> Installing Ubuntu/Debian host build dependencies (Zephyr + Rust Studio)..."
  sudo apt-get update
  sudo apt-get install -y --no-install-recommends \
    git cmake ninja-build gperf ccache dfu-util device-tree-compiler \
    wget curl xz-utils file make gcc g++ pkg-config \
    python3 python3-venv python3-pip python3-tk \
    libffi-dev libssl-dev ca-certificates \
    libudev-dev libgl1-mesa-dev libxkbcommon-dev libwayland-dev
fi

# Verify essential host tools are present.
missing=()
for cmd in git cmake ninja dtc python3 tar xz; do
  if ! command -v "${cmd}" >/dev/null 2>&1; then
    missing+=("${cmd}")
  fi
done
if ! command -v curl >/dev/null 2>&1 && ! command -v wget >/dev/null 2>&1; then
  missing+=("curl")
fi
if [[ ${#missing[@]} -gt 0 ]]; then
  echo "Error: missing required host tools: ${missing[*]}" >&2
  echo "On Ubuntu/Debian, re-run with --install-apt or run:" >&2
  echo "  sudo apt-get install -y git cmake ninja-build gperf ccache device-tree-compiler pkg-config curl xz-utils python3 python3-venv python3-pip python3-tk libudev-dev libgl1-mesa-dev libxkbcommon-dev libwayland-dev" >&2
  exit 1
fi

cd "${WORKSPACE_DIR}"

# 1. Python virtualenv + requirements + protoc wrapper
VENV_DIR="${WORKSPACE_DIR}/.venv"
if [[ ! -d "${VENV_DIR}" ]]; then
  echo "==> Creating Python virtualenv at ${VENV_DIR}..."
  python3 -m venv "${VENV_DIR}"
fi
# shellcheck disable=SC1091
source "${VENV_DIR}/bin/activate"

echo "==> Installing Python dependencies..."
pip install --upgrade pip
pip install -r "${APP_DIR}/tools/requirements.txt"

# Create a protoc shim backed by grpc_tools.protoc so Pigweed's proto3/editions
# codegen always gets a modern libprotoc matching the venv's protobuf package.
cat > "${VENV_DIR}/bin/protoc" <<EOF
#!${VENV_DIR}/bin/python3
import pathlib, sys
import grpc_tools
from grpc_tools import protoc

_inc = str(pathlib.Path(grpc_tools.__file__).resolve().parent / "_proto")
sys.exit(protoc.main(["protoc", f"-I{_inc}", *sys.argv[1:]]))
EOF
chmod +x "${VENV_DIR}/bin/protoc"
echo "==> Configured protoc shim: $("${VENV_DIR}/bin/protoc" --version)"

# 2. Initialize west workspace from local manifest
if [[ ! -d "${WORKSPACE_DIR}/.west" ]]; then
  echo "==> Initializing west workspace from ${APP_NAME}/west.yml..."
  west init -l "${APP_DIR}"
fi

# 3. Fetch Zephyr, allowlisted modules, and pinned Pigweed
echo "==> Updating west projects (Zephyr v4.5.1 + modules + Pigweed)..."
if (( SHALLOW )); then
  west update --narrow -o=--depth=1
else
  west update --narrow
fi

echo "==> Exporting Zephyr CMake package..."
west zephyr-export

if (( ! SKIP_BLOBS )); then
  echo "==> Fetching Espressif Wi-Fi/BLE binary blobs (hal_espressif)..."
  west blobs fetch hal_espressif
fi

# 4. Install Zephyr SDK minimal + ESP32-S3 Xtensa toolchain
if (( ! SKIP_SDK )); then
  if [[ -d "${ZEPHYR_SDK_INSTALL_DIR}/gnu/${TOOLCHAIN}" ]]; then
    echo "==> Zephyr SDK already present at ${ZEPHYR_SDK_INSTALL_DIR}"
  else
    ARCH="$(uname -m)"
    case "${ARCH}" in
      x86_64|aarch64) ;;
      *)
        echo "Error: unsupported Linux architecture '${ARCH}' for Zephyr SDK" >&2
        exit 1
        ;;
    esac
    TARBALL="zephyr-sdk-${ZEPHYR_SDK_VERSION}_linux-${ARCH}_minimal.tar.xz"
    URL="https://github.com/zephyrproject-rtos/sdk-ng/releases/download/v${ZEPHYR_SDK_VERSION}/${TARBALL}"
    SDK_PARENT="$(dirname "${ZEPHYR_SDK_INSTALL_DIR}")"
    mkdir -p "${SDK_PARENT}"

    TMP_TAR="$(mktemp "/tmp/${TARBALL}.XXXXXX")"
    trap 'rm -f "${TMP_TAR}"' EXIT
    echo "==> Downloading ${URL}..."
    if command -v curl >/dev/null 2>&1; then
      curl -fL --progress-bar -o "${TMP_TAR}" "${URL}"
    else
      wget -O "${TMP_TAR}" "${URL}"
    fi

    echo "==> Extracting Zephyr SDK to ${SDK_PARENT}..."
    tar -xf "${TMP_TAR}" -C "${SDK_PARENT}"
    rm -f "${TMP_TAR}"

    echo "==> Installing ${TOOLCHAIN} toolchain..."
    (cd "${ZEPHYR_SDK_INSTALL_DIR}" && ./setup.sh -t "${TOOLCHAIN}" -c)
  fi
fi

cat <<EOF

==> Workspace setup complete!
    Workspace:  ${WORKSPACE_DIR}
    Virtualenv: ${VENV_DIR}
    Zephyr SDK: ${ZEPHYR_SDK_INSTALL_DIR}

Next steps:
  Build & flash:  ${APP_DIR}/tools/flash.sh
  Rust Studio:    ${APP_DIR}/tools/build-gui.sh build
  RPC console:    source ${VENV_DIR}/bin/activate && python ${APP_DIR}/tools/console.py
  Live mirror:    source ${VENV_DIR}/bin/activate && python ${APP_DIR}/tools/mirror.py
  Hardware tests: ${APP_DIR}/tools/run-tests.sh

Linux USB-Serial/JTAG permissions (if /dev/ttyACM* says Permission denied):
  sudo usermod -aG dialout "\$USER"
  echo 'SUBSYSTEM=="tty", ATTRS{idVendor}=="303a", MODE="0660", GROUP="plugdev", TAG+="uaccess"' | sudo tee /etc/udev/rules.d/99-espressif-usb-jtag.rules >/dev/null
  sudo udevadm control --reload-rules && sudo udevadm trigger
EOF
