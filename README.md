# T-Dongle S3 — Zephyr + Pigweed

LilyGO T-Dongle S3 / S3 Plus (ESP32-S3, 0.96" 160x80 ST7735R LCD, APA102 LED,
BOOT button, Wi-Fi, microSD slot inside the USB-A plug). This directory is the
west manifest repo; the workspace root is its parent.

> **New to RF or this tool?** Start with our beginner-friendly learning guides:
> - **[Interactive RF & Wireless PHY Lab Webpage](https://henryeherman.github.io/t-dongle-s3-rf-lab/)** *(source: [docs/index.html](docs/index.html))* — Live in any browser (or open locally with zero server!) for interactive 2.4 GHz spectrum, Wi-Fi QAM / BLE GFSK, and Distance Radar simulators + a saveable lab logbook!
> - **[T-Dongle S3 RF Explorer's Guide](docs/EXPLORER_GUIDE.md)** — Illustrated Markdown guide to the dongle, Rust GUI, all 8 modes, and 5 quick missions.
> - **[Intro to RF, Wi-Fi & Bluetooth Physical Layers (Hands-On Lab)](docs/RF_PHY_LAB.md)** — Illustrated Markdown deep-dive into 2.4 GHz spectrum, Wi-Fi OFDM vs. BLE GFSK, coexistence, multipath, and 6 interactive lab activities!

| Project  | Revision | Path                   |
|----------|----------|------------------------|
| Zephyr   | v4.5.1   | `zephyr/`              |
| Pigweed  | pinned   | `modules/lib/pigweed/` |

## Setup from scratch

This repository is a Zephyr [west](https://docs.zephyrproject.org/latest/develop/west/)
manifest repo (`west.yml` pins Zephyr `v4.5.1`, allowlisted modules including
`hal_espressif`/`mbedtls`/`tf-psa-crypto`/`nanopb`, and Google Pigweed).

### Option A: Native Linux host

```bash
mkdir -p ~/src/t-dongle && cd ~/src/t-dongle
git clone https://github.com/henryeherman/t-dongle-s3-rf-lab.git app

# Installs .venv + protoc shim, runs west init/update + hal_espressif blobs,
# and installs Zephyr SDK 1.0.0 minimal + xtensa-espressif_esp32s3_zephyr-elf.
# (Add --install-apt on a fresh Ubuntu/Debian machine to install host tools & Rust Studio libs too.)
./app/tools/setup.sh

# On a fresh Linux machine, grant non-root access to Espressif USB-Serial/JTAG:
sudo usermod -aG dialout "$USER"
echo 'SUBSYSTEM=="tty", ATTRS{idVendor}=="303a", MODE="0660", GROUP="plugdev", TAG+="uaccess"' \
  | sudo tee /etc/udev/rules.d/99-espressif-usb-jtag.rules >/dev/null
sudo udevadm control --reload-rules && sudo udevadm trigger

# Build & flash:
./app/tools/flash.sh
```

### Option B: Dockerized build (zero host SDK / toolchain setup)

```bash
mkdir -p ~/src/t-dongle && cd ~/src/t-dongle
git clone https://github.com/henryeherman/t-dongle-s3-rf-lab.git app

# 1. Bootstrap west workspace + Espressif blobs inside Docker:
./app/tools/docker-build.sh --init

# 2. Build firmware (outputs to build-docker/zephyr/zephyr.bin, owned by your UID):
./app/tools/docker-build.sh

# Optional: build + flash directly from Docker, or drop into container shell:
./app/tools/docker-build.sh -P --flash
./app/tools/docker-build.sh --shell
```

## Build / flash

```bash
# One-command build + auto-detect port + flash (from any directory):
./app/tools/flash.sh

# Useful flags:
./app/tools/flash.sh -n                 # Flash last build without rebuilding
./app/tools/flash.sh -n -d build-docker # Flash firmware built via Docker
./app/tools/flash.sh -b                 # Build only
./app/tools/flash.sh -P -t              # Pristine rebuild, flash, and run live pytest
./app/tools/flash.sh --bootrom          # Enter ROM download mode over RPC, then flash
./app/tools/flash.sh -p /dev/ttyACM1
```

Or manually via `west`:

```bash
source .venv/bin/activate        # from the workspace root
ZEPHYR_SDK_INSTALL_DIR=~/zephyr-sdk-1.0.0 \
  PW_ROOT=$PWD/modules/lib/pigweed \
  PW_PIGWEED_CIPD_INSTALL_DIR=$PWD/.venv \
  west build --sysbuild -b tdongle_s3/esp32s3/procpu -p auto app
west flash --esp-device "$(readlink -f /dev/serial/by-id/usb-Espressif_USB_JTAG*)"
```

If flashing fails, pass `--bootrom` or hold BOOT while plugging the dongle in.

## Pigweed RPC Console & Tests (Phase 1: HDLC over USB-Serial/JTAG)

The dongle multiplexes Pigweed RPC (`pw::hdlc::kDefaultRpcAddress = 'R'`) and
Zephyr/Pigweed logs (`pw::hdlc::kDefaultLogAddress = 1`) over USB-Serial/JTAG.
Zephyr shell commands (including `wifi` and `net`) are exposed through the
`tdongle.Dongle/ExecShell` RPC.

```bash
source .venv/bin/activate

# Interactive pw_console TUI (live Device Logs pane + Python REPL with helpers):
python app/tools/console.py

# Switch to native Zephyr shell and attach a raw terminal (Ctrl+] returns to RPC):
python app/tools/console.py --shell

# One-shot CLI & read-only Wi-Fi/LAN diagnostic helpers:
python app/tools/console.py --status
python app/tools/console.py --scan                  # 2.4 GHz AP scan + RSSI + insights
python app/tools/console.py --channels              # 2.4 GHz channel overlap analyzer
python app/tools/console.py --ble                   # Passive BLE 5 advertisement scan
python app/tools/console.py --link                  # Connected RSSI, PHY, IP & GW RTT
python app/tools/console.py --distance              # RSSI path-loss distance estimate
python app/tools/console.py --distance --dist-kind ble --dist-env open
python app/tools/console.py --lan                   # Polite /24 LAN device & MAC scan
python app/tools/console.py --view distance         # Switch LCD: pet|overview|channels|waterfall|aps|link|distance|ble
python app/tools/console.py --cmd "wifi status"
python app/tools/console.py --cmd "wifi connect -s MY_SSID -p MY_PASS -k 1"
python app/tools/console.py --bootrom

# Native Rust HD Dashboard & Controller GUI (zero Python required):
./app/tools/gui.sh                           # Opens T-Dongle S3 Studio (HD views + live LCD mirror + controls)
./app/tools/gui.sh --probe                   # Headless Rust HDLC/RPC hardware smoke test

# Live LCD mirror (Tkinter GUI, 24-bit ANSI terminal, Web browser, or PNG):
python app/tools/mirror.py                          # GUI window (or ANSI if headless)
python app/tools/mirror.py --ansi                   # Live truecolor terminal mirror
python app/tools/mirror.py --web --http-port 8765   # Live browser mirror
python app/tools/mirror.py --view channels --save channels.png

# Live hardware RPC + shell-switch + radio integration tests:
pytest -v app/tools/test_rpc.py
pytest -v app/tools/test_rpc.py --run-bootrom   # also tests RebootToBootloader
```

### Interactive 160x80 LCD Views (`BOOT` button or `--view`)

Short-press `BOOT` (or call `SetView` RPC) to cycle through 8 read-only views:
1. **Pet *(default boot view)*** — Pixel-art RF companion (**Mochi** the kitten or **Biscuit** the puppy, switchable via `--pet kitten|puppy` / `SetPet` RPC) whose face, animations, speech bubble, and APA102 breathing LED react live to RF congestion, RSSI, Wi-Fi/BLE scans, and APs/BLE devices met.
2. **Overview** — IPv4 / app header, uptime clock (or custom RPC message), `BOOT` counter + live RSSI / AP count badge.
3. **Channels** — 2.4 GHz spectrum congestion bar chart across channels 1–13 with `1 / 6 / 11` markers and recommended cleanest channel.
4. **Waterfall** — Live 2.4 GHz SDR-style spectrum trace + scrolling thermal waterfall across channels 1–13 with `1 / 6 / 11` markers and heatmap scale.
5. **APs** — Smoothly scrolling list of all discovered nearby SSIDs (up to 48) with channel, color-coded RSSI (dBm), and vertical scrollbar.
6. **Link** — Live scrolling RSSI sparkline (-95 to -30 dBm with -60/-75 dBm gridlines), channel, and discovered LAN host count.
7. **Distance** — Animated RF proximity radar + fixed-point log-distance path-loss estimator (`~m`, uncertainty band, zone, closer/farther trend) for connected/strongest Wi-Fi AP or any locked Wi-Fi/BLE target.
8. **BLE** — Passive Bluetooth 5 LE observer smoothly scrolling through nearby BLE devices (up to 48) with Public/Random MAC indicator, vendor/name, and RSSI (dBm).

### Mode Switching (RPC ↔ Native Zephyr Shell)

- **RPC → Zephyr shell:** call `tdongle.Dongle/SetConsoleMode(CONSOLE_MODE_ZEPHYR_SHELL)` (or run `python app/tools/console.py --shell`), or press **`Ctrl+]` ×3** (`0x1D 0x1D 0x1D`) in any plain serial terminal.
- **Zephyr shell → RPC:** type `rpc` at the `uart:~$ ` prompt, or press **`Ctrl+]`** (`0x1D`) once.
- Both modes also support entering ROM download mode (`RebootToBootloader` RPC or `uart:~$ bootrom`).

Both `console.py` and `pytest` auto-detect the Espressif USB-Serial/JTAG port
(override with `--port /dev/ttyACM1` or `TDONGLE_PORT`).

## Layout

- `proto/dongle.proto` / `proto/dongle.options` — `tdongle.Dongle` Nanopb RPC
  service (`GetStatus`, `SetLed`, `DisplayMessage`, `ExecShell`,
  `RebootToBootloader`).
- `src/rpc_server.{h,cc}` — HDLC UART transport, HDLC-framed Zephyr log
  backend, and Pigweed RPC handlers.
- `src/dongle_state.h` — thread-safe state shared between `main.cc` and RPCs.
- `src/screen.{h,cc}` — ST7735R RGB565 framebuffer driver using Zephyr's
  built-in 10x16 / 15x24 / 20x32 CFB fonts.
- `src/main.cc` — uptime clock / custom RPC banner, Wi-Fi IPv4 title bar,
  APA102 LED (rainbow or RPC override), and debounced BOOT button counter.
- `west.yml` — pinned Zephyr `v4.5.1` + modules + Google Pigweed manifest.
- `Dockerfile` / `.dockerignore` — Ubuntu 24.04 build image with Zephyr SDK 1.0.0 (`xtensa-espressif_esp32s3_zephyr-elf`), `/opt/venv`, and `protoc` shim.
- `tools/setup.sh` / `tools/requirements.txt` — from-scratch native workspace bootstrapper.
- `tools/docker-build.sh` — Docker wrapper for `--init`, incremental/pristine builds, `--flash`, and `--shell`.
- `gui/` — native Rust (`eframe`/`egui`) HD dashboard & controller with pure-Rust Pigweed HDLC RPC client (HD renderers for all 8 RF Lab views, built-in **SDR Spectrum Mode** with linear-power RMS bucket averaging & GPU waterfall, live 160×80 LCD mirror, MCUboot OTA updates, USB Flash Drive switcher, and a local Unix-socket JSON control RPC `--ctl` + spotlight/tutor overlay).
- `web-studio/` — standalone zero-install **Web Serial Studio** alternative for Chromebooks, Chrome, and Edge (`web-studio/index.html`, `web-studio/js/tdongle_webserial.js`, `web-studio/serve.sh`), kept separate from the static `docs/` pages. Supports both RF Lab (Pigweed HDLC RPC) and 2.4 GHz Hardware SDR Mode directly in the browser.
- `sdr/` — standalone receive-only **2.4 GHz Hardware SDR Spectrum Analyzer** companion firmware (`2402–2481 MHz`, 80 × 1 MHz bins, 8× peak-detect, coprime anti-aliasing sweep, 96-byte CRC16 `"SDR1"` binary streaming, and MCUboot A/B swapping via `/SD:/apps/sdr.bin` ↔ `rflab.bin`). See [docs/sdr.html](https://henryeherman.github.io/t-dongle-s3-rf-lab/sdr.html).
- `tools/build-gui.sh` — build, launch, probe, control (`--ctl`), or run guided labs (`lab tour|wifi|sdr`) for Rust Studio.
- `tools/guided_labs.py` — interactive agent-led tours and hands-on RF Labs that highlight live Studio regions & 2.4 GHz frequency bands.
- `tools/run-tests.sh` — runs Rust unit tests + live Pigweed RPC & streaming throughput benchmark tests (`test_rpc.py`).
- `tools/flash.sh` — one-command host build & auto-detect USB-JTAG flasher.
- `tools/dongle_client.py` — reusable Python `DongleClient` over `pw_hdlc` +
  `pw_rpc` (with sliding-window bidirectional streaming `UploadFile` / `OtaUpload`).
- `tools/console.py` — interactive `pw_console` TUI + one-shot CLI.
- `tools/mirror.py` — live LCD mirror (Tkinter GUI, 24-bit ANSI, Web, PNG).
- `tools/test_rpc.py` — `pytest` live hardware RPC + SD streaming benchmark test suite.

## Pre-Built Studio Releases (macOS Apple Silicon, macOS Intel, Linux & Chromebook Web Serial)

- **Chromebook / Chrome / Edge (Standalone Web Serial Studio):** Open [https://henryeherman.github.io/t-dongle-s3-rf-lab/studio/](https://henryeherman.github.io/t-dongle-s3-rf-lab/studio/) over HTTPS (deployed from `web-studio/`), or serve locally via `./web-studio/serve.sh`.
- **macOS Apple Silicon (M1/M2/M3/M4):** `T-Dongle-S3-Studio-macos-arm64.zip` from [GitHub Releases](https://github.com/henryeherman/t-dongle-s3-rf-lab/releases)
- **macOS Intel:** `T-Dongle-S3-Studio-macos-x86_64.zip`
- **Linux x86_64:** `T-Dongle-S3-Studio-linux-x86_64.tar.gz`

## License

Licensed under the [Apache License, Version 2.0](LICENSE).
Third-party dependencies (Zephyr, Pigweed, Espressif HAL/blobs fetched via
`west`, and Rust crates in `gui/Cargo.lock`) retain their respective licenses.
