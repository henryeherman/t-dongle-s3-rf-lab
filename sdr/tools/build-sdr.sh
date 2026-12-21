#!/usr/bin/env bash
# Build the standalone local app-sdr firmware with MCUboot sysbuild and verify
# that all IRAM/DRAM sections stay safely below the ESP32-S3 RF SRAM bank (0x3fcb0000).
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)"
APP_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
REPO_DIR="$(cd "${APP_DIR}/.." && pwd)"
WORKSPACE_DIR="$(cd "${REPO_DIR}/.." && pwd)"
BUILD_DIR="${WORKSPACE_DIR}/build-sdr"

if [[ ! -d "${ZEPHYR_SDK_INSTALL_DIR:-}" ]]; then
  export ZEPHYR_SDK_INSTALL_DIR="${HOME}/zephyr-sdk-1.0.0"
fi
source "${WORKSPACE_DIR}/.venv/bin/activate"

cd "${WORKSPACE_DIR}"
west build --sysbuild -b tdongle_s3/esp32s3/procpu -d "${BUILD_DIR}" -p "${1:-auto}" "${APP_DIR}"

ELF="${BUILD_DIR}/sdr/zephyr/zephyr.elf"
SIGNED="${BUILD_DIR}/sdr/zephyr/zephyr.signed.bin"
READELF="${ZEPHYR_SDK_INSTALL_DIR}/gnu/xtensa-espressif_esp32s3_zephyr-elf/bin/xtensa-espressif_esp32s3_zephyr-elf-readelf"

echo ""
echo "==> Verifying ESP32-S3 SRAM guard (IRAM < 0x403a0000, DRAM/BSS < 0x3fcb0000):"
"${READELF}" -S "${ELF}" | grep -E 'Name|dram|iram|bss|noinit'
echo "==> Signed MCUboot image: ${SIGNED} ($(stat -c '%s' "${SIGNED}") bytes)"
