#!/usr/bin/env bash
# Flash app-sdr (optionally with MCUboot) to the connected T-Dongle S3 and
# optionally capture serial console output.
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

DO_BUILD=0
DO_FLASH=1
FLASH_BOOTLOADER=0
FLASH_RFLAB=0
MONITOR_SECS=0
SEND_KEYS=""

while [[ $# -gt 0 ]]; do
  case "$1" in
    -b|--build) DO_BUILD=1; shift ;;
    --no-flash) DO_FLASH=0; shift ;;
    --with-mcuboot) FLASH_BOOTLOADER=1; shift ;;
    --rflab) FLASH_RFLAB=1; shift ;;
    --monitor) MONITOR_SECS="${2:-4}"; shift 2 ;;
    --send) SEND_KEYS="$2"; shift 2 ;;
    *) echo "Unknown option: $1" >&2; exit 2 ;;
  esac
done

if (( DO_BUILD )); then
  "${SCRIPT_DIR}/build-sdr.sh" auto
fi

shopt -s nullglob
matches=(/dev/serial/by-id/usb-Espressif_USB_JTAG*)
shopt -u nullglob
if [[ ${#matches[@]} -eq 0 ]]; then
  echo "Error: T-Dongle S3 USB-JTAG port not found." >&2
  exit 1
fi
PORT="$(readlink -f "${matches[0]}")"

if (( DO_FLASH )); then
  cd "${WORKSPACE_DIR}"
  APP_BIN="${BUILD_DIR}/sdr/zephyr/zephyr.signed.bin"
  if (( FLASH_RFLAB )); then
    APP_BIN="${WORKSPACE_DIR}/build/app/zephyr/zephyr.signed.bin"
  fi
  if (( FLASH_BOOTLOADER )); then
    esptool --chip esp32s3 --no-stub -p "${PORT}" -b 460800 write-flash \
      --flash-mode dio --flash-freq 80m --flash-size 16MB \
      0x0 "${BUILD_DIR}/mcuboot/zephyr/zephyr.bin" \
      0x20000 "${APP_BIN}"
  else
    esptool --chip esp32s3 --no-stub -p "${PORT}" -b 460800 write-flash \
      --flash-mode dio --flash-freq 80m --flash-size 16MB \
      0x20000 "${APP_BIN}"
  fi
fi

if (( MONITOR_SECS > 0 )); then
  python -u - "${PORT}" "${MONITOR_SECS}" "${SEND_KEYS}" <<'PY'
import serial, sys, time
port, secs, keys = sys.argv[1], float(sys.argv[2]), sys.argv[3]
s = serial.Serial(port, 115200, timeout=0.3, write_timeout=1.0)
t0 = time.time()
sent = False
buf = bytearray()
while time.time() - t0 < secs:
    if keys and not sent and (time.time() - t0) > 1.5:
        try:
            s.write(keys.encode())
        except Exception as e:
            print("write_err:", e)
        sent = True
    d = s.read(512)
    if d:
        buf.extend(d)
s.close()
print(f"CAPTURED {len(buf)} bytes:")
print(buf.decode("utf-8", errors="replace")[:3500])
PY
fi
