#!/usr/bin/env python3
"""End-to-end integration test for T-Dongle S3 Studio RF Lab <-> SDR Mode switching.

Drives `tdongle-gui --headless` through its local Unix-socket JSON control RPC
(`--ctl`) to verify:
  1. Connecting in RF Lab Mode
  2. Switching to SDR Spectrum Mode (`--ctl enter-sdr` -> MCUboot swap)
  3. Receiving live high-FPS binary `SDR1` spectrum frames + live RX gain control
  4. Switching back to RF Lab Mode (`--ctl exit-sdr` -> MCUboot swap)
"""

from __future__ import annotations

import argparse
import json
import pathlib
import subprocess
import sys
import time

REPO_DIR = pathlib.Path(__file__).resolve().parents[2]
GUI_BIN = REPO_DIR / "gui" / "target" / "release" / "tdongle-gui"


def ctl(sock: str, *args: str) -> dict:
    out = subprocess.check_output(
        [str(GUI_BIN), "--ctl-sock", sock, "--ctl", *args], text=True
    ).strip()
    return json.loads(out)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sock", default="/tmp/tdongle-studio-e2e.sock")
    parser.add_argument("--min-frames", type=int, default=15)
    args = parser.parse_args()

    proc = subprocess.Popen([str(GUI_BIN), "--headless", "--ctl-sock", args.sock])
    try:
        # 1. Wait for Studio to connect (in either RF Lab or SDR Mode).
        st = None
        for _ in range(30):
            time.sleep(0.3)
            try:
                st = ctl(args.sock, "status")
                if st["connected"]:
                    break
            except Exception:
                pass
        assert st and st["connected"], f"Studio did not connect: {st}"
        if st["device_mode"] == "sdr":
            print("0. Dongle started in SDR Mode; returning to RF Lab first...")
            ctl(args.sock, "exit-sdr")
            deadline = time.monotonic() + 80.0
            while time.monotonic() < deadline:
                time.sleep(1.0)
                st = ctl(args.sock, "status")
                if st["connected"] and st["device_mode"] == "rflab":
                    break
        assert st["connected"] and st["device_mode"] == "rflab", (
            f"Expected RF Lab Mode, got: {st}"
        )
        print(f"1. Connected RF Lab: uptime_ms={st['uptime_ms']} sd_mounted={st['sd_mounted']}")

        # 2. Switch RF Lab -> SDR Spectrum Mode.
        resp = ctl(args.sock, "enter-sdr")
        print(f"2. enter-sdr -> {resp}")
        deadline = time.monotonic() + 65.0
        while time.monotonic() < deadline:
            time.sleep(1.0)
            st = ctl(args.sock, "status")
            if (
                st["connected"]
                and st["device_mode"] == "sdr"
                and st["sdr"]["seq"] >= args.min_frames
            ):
                break
        print(f"3. Live SDR Mode: {st['sdr']}")
        assert (
            st["connected"]
            and st["device_mode"] == "sdr"
            and st["sdr"]["seq"] >= args.min_frames
        ), f"Failed to enter live SDR Mode: {st} logs={ctl(args.sock, 'logs', '20')}"

        # 3. Verify live RX gain adjustment (+4 dB).
        orig_gain = st["sdr"]["rx_gain"]
        ctl(args.sock, "sdr-gain", "+")
        time.sleep(0.5)
        st2 = ctl(args.sock, "status")
        print(f"4. After sdr-gain +: rx_gain={st2['sdr']['rx_gain']} fps={st2['sdr']['fps']}")
        assert st2["sdr"]["rx_gain"] == min(76, orig_gain + 4), f"Gain did not change: {st2['sdr']}"

        # 4. Switch SDR -> RF Lab Mode.
        resp = ctl(args.sock, "exit-sdr")
        print(f"5. exit-sdr -> {resp}")
        deadline = time.monotonic() + 80.0
        while time.monotonic() < deadline:
            time.sleep(1.0)
            st = ctl(args.sock, "status")
            if st["connected"] and st["device_mode"] == "rflab":
                break
        print(f"6. Back in RF Lab Mode: uptime_ms={st['uptime_ms']}")
        assert st["connected"] and st["device_mode"] == "rflab", (
            f"Failed to return to RF Lab Mode: {st} logs={ctl(args.sock, 'logs', '25')}"
        )

        events = ctl(args.sock, "logs", "25")["studio_events"]
        print(f"7. Studio trace ({len(events)} events):")
        for ev in events:
            print(f"   - {ev}")
        print("=== FULL RF LAB <-> SDR STUDIO INTEGRATION TEST PASSED! ===")
        return 0
    finally:
        try:
            ctl(args.sock, "quit")
        except Exception:
            pass
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()


if __name__ == "__main__":
    raise SystemExit(main())
