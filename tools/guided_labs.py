#!/usr/bin/env python3
"""Interactive agent-led tours and hands-on RF Labs for T-Dongle S3 Studio.

Drives a running `tdongle-gui` window via its local Unix-socket control RPC
(`--ctl`) — highlighting live UI regions and 2.4 GHz frequency bands, switching
views/modes, and pausing at each step until the learner clicks "Got it / Next".

Usage:
  python3 app/tools/guided_labs.py tour          # Studio feature walkthrough
  python3 app/tools/guided_labs.py wifi          # Lab 1: 2.4 GHz Wi-Fi Congestion
  python3 app/tools/guided_labs.py sdr           # Lab 2: Live Hardware SDR Spectrum
  python3 app/tools/guided_labs.py tour --demo   # Auto-advance every 4s
"""

from __future__ import annotations

import argparse
import json
import pathlib
import subprocess
import sys
import time

APP_DIR = pathlib.Path(__file__).resolve().parents[1]
GUI_BIN = APP_DIR / "gui" / "target" / "release" / "tdongle-gui"
DEFAULT_SOCK = "/tmp/tdongle-studio.sock"


class StudioTutor:
    def __init__(self, sock: str = DEFAULT_SOCK, demo_delay: float | None = None) -> None:
        self.sock = sock
        self.demo_delay = demo_delay

    def ctl(self, *args: str) -> dict:
        out = subprocess.check_output(
            [str(GUI_BIN), "--ctl-sock", self.sock, "--ctl", *args], text=True
        ).strip()
        return json.loads(out)

    def wait_ack(self, seq: int) -> bool:
        """Waits until the learner clicks 'Got it / Next' (or dismisses the card)."""
        if self.demo_delay is not None:
            time.sleep(self.demo_delay)
            return True
        while True:
            time.sleep(0.25)
            st = self.ctl("status")
            t = st.get("tutor", {})
            if not t.get("card_active", False):
                return False  # User dismissed the lab
            if t.get("seq") == seq and t.get("acked", False):
                return True

    def step(
        self,
        badge: str,
        title: str,
        body: str,
        highlight: tuple[str, ...] | None = None,
    ) -> bool:
        if highlight:
            self.ctl(*highlight)
        else:
            self.ctl("highlight-clear")
        res = self.ctl("tutor", f"{badge} | {title} | {body}")
        seq = int(res.get("seq", 0))
        return self.wait_ack(seq)

    def clear(self) -> None:
        self.ctl("tutor-clear")


def run_tour(t: StudioTutor) -> None:
    steps = [
        (
            "TOUR • 1/6",
            "Welcome to T-Dongle S3 Studio!",
            "This dashboard controls your LilyGO T-Dongle S3 over USB. Everything here is strictly read-only RF exploration — you can inspect Wi-Fi, Bluetooth LE, and raw 2.4 GHz radio energy safely.",
            ("highlight", "top_bar", "Connection & Mode Bar"),
            None,
        ),
        (
            "TOUR • 2/6",
            "Live Hardware LCD Mirror",
            "This panel mirrors the actual 160x80 color screen on your USB dongle in real time! When you press the physical BOOT button on the dongle, both screens switch together.",
            ("highlight", "lcd_mirror", "Live 160x80 Dongle Screen"),
            ("view", "pet"),
        ),
        (
            "TOUR • 3/6",
            "Switch Between RF Views",
            "Use these tabs (or the BOOT button on the dongle) to jump between your RF Pet, 2.4 GHz Channel Congestion, Waterfall, Wi-Fi AP list, BLE Radar, and Distance Estimator.",
            ("highlight", "view_tabs", "RF Lab View Tabs"),
            ("view", "channels"),
        ),
        (
            "TOUR • 4/6",
            "Live Channel Analyzer",
            "Let's run a fresh 2.4 GHz Wi-Fi scan! Notice how channels 1, 6, and 11 are the only three non-overlapping 20 MHz channels in 2.4 GHz. Taller bars mean more overlapping traffic.",
            ("highlight", "canvas", "2.4 GHz Channel Congestion"),
            ("scan-wifi",),
        ),
        (
            "TOUR • 5/6",
            "Device Modes (SDR & USB Drive)",
            "Right here you can hot-swap the dongle's firmware via MCUboot into full 2.4 GHz Hardware SDR Spectrum Mode, or switch into USB Flash Drive Mode to read/write microSD files.",
            ("highlight", "mode_buttons", "Hot-Swap Firmware Modes"),
            None,
        ),
        (
            "TOUR • 6/6",
            "Live Device Shell & Logs",
            "At the bottom is a live Zephyr shell and HDLC log viewer. Try running 'wifi status' or 'kernel uptime' anytime — you're ready to explore!",
            ("highlight", "drawer", "Zephyr Shell & Live Logs"),
            None,
        ),
    ]
    for badge, title, body, hl, action in steps:
        if action:
            t.ctl(*action)
            time.sleep(0.3)
        if not t.step(badge, title, body, hl):
            break
    t.clear()


def run_wifi_lab(t: StudioTutor) -> None:
    t.ctl("view", "channels")
    t.ctl("scan-wifi")
    if not t.step(
        "LAB 1 • 1/3",
        "2.4 GHz Wi-Fi Congestion Detective",
        "We just scanned every 2.4 GHz Wi-Fi router in range. Because each Wi-Fi channel is 20 MHz wide (4 channels wide!), routers on Ch 3 overlap BOTH Ch 1 and Ch 6 and slow everyone down.",
        ("highlight", "canvas", "Watch Channel Overlap Scores"),
    ):
        return

    t.ctl("view", "aps")
    if not t.step(
        "LAB 1 • 2/3",
        "Signal Strength (RSSI in dBm)",
        "RSSI is measured in dBm (negative numbers). Closer to 0 is stronger! -45 dBm is right next to a router, -70 dBm is solid, and -85 dBm is near the edge of range. Notice how 10 dB = 10x power!",
        ("highlight", "canvas", "Strongest APs Ranked at Top"),
    ):
        return

    t.ctl("view", "distance")
    t.step(
        "LAB 1 • 3/3",
        "Inverse-Square Law & Distance Radar",
        "Try walking closer to or farther from your router and watch the RSSI and distance estimate respond! Walls and people absorb 2.4 GHz waves (especially water!), causing extra path loss.",
        ("highlight", "canvas", "Live Log-Distance Estimator"),
    )
    t.clear()


def run_sdr_lab(t: StudioTutor) -> None:
    st = t.ctl("status")
    if st.get("device_mode") != "sdr":
        t.ctl("tutor", "LAB 2 • SETUP | Switching to Hardware SDR Mode | Swapping firmware via MCUboot into 2.4 GHz Hardware SDR (~20s). Watch your dongle's screen!")
        t.ctl("enter-sdr")
        deadline = time.monotonic() + 65.0
        while time.monotonic() < deadline:
            time.sleep(1.0)
            st = t.ctl("status")
            if st.get("connected") and st.get("device_mode") == "sdr" and st["sdr"]["seq"] >= 5:
                break
        if st.get("device_mode") != "sdr":
            t.ctl("tutor", "LAB 2 • ERROR | Could Not Enter SDR Mode | Make sure /SD:/apps/sdr.bin is staged on the microSD card.")
            return

    if not t.step(
        "LAB 2 • 1/4",
        "Raw 2.4 GHz Radio Energy!",
        "You're now seeing raw hardware I^2 + Q^2 RF power across 2402-2481 MHz (1 MHz per bin) — not decoded packets, but the actual electromagnetic waves in the air!",
        ("highlight", "spectrum", "Live 80-Bin 2.4 GHz Spectrum"),
    ):
        return

    if not t.step(
        "LAB 2 • 2/4",
        "Spot Wi-Fi Channel 6 (2427-2447 MHz)",
        "Look inside the highlighted purple band: Wi-Fi Channel 6 occupies a full 20 MHz slice centered at 2437 MHz. Try loading a webpage on your phone and watch bright bursts appear in the waterfall!",
        ("highlight-freq", "2427", "2447", "Wi-Fi Ch 6 (20 MHz Band)"),
    ):
        return

    if not t.step(
        "LAB 2 • 3/4",
        "Spot Narrowband BLE Beacons (2480 MHz)",
        "Now look at the far right edge at 2480 MHz (BLE Advertising Channel 39). Unlike wide 20 MHz Wi-Fi bursts, Bluetooth LE beacons are crisp 1-2 MHz spikes tucked safely outside Wi-Fi Ch 11!",
        ("highlight-freq", "2478", "2481", "BLE Adv Ch 39 (2480 MHz)"),
    ):
        return

    t.step(
        "LAB 2 • 4/4",
        "Experiment with RX Gain & Waterfall",
        "Try clicking '+' or '-' on RX Gain in the toolbar above to see how amplifier gain raises both signals and the thermal noise floor. When done, click 'Return to RF Lab Mode' anytime!",
        ("highlight", "sdr_controls", "Try RX Gain, Palettes & Pause"),
    )
    t.clear()


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("lab", choices=["tour", "wifi", "sdr"], help="Which guided lab to run")
    parser.add_argument("--sock", default=DEFAULT_SOCK, help="Studio control RPC socket path")
    parser.add_argument(
        "--demo",
        type=float,
        nargs="?",
        const=4.0,
        default=None,
        help="Auto-advance each step after N seconds instead of waiting for click",
    )
    args = parser.parse_args()

    tutor = StudioTutor(sock=args.sock, demo_delay=args.demo)
    try:
        st = tutor.ctl("status")
        if not st.get("ok"):
            print(f"Studio RPC error: {st}", file=sys.stderr)
            return 1
    except Exception as exc:
        print(f"Cannot reach T-Dongle S3 Studio ({exc}). Launch tdongle-gui first!", file=sys.stderr)
        return 1

    if args.lab == "tour":
        run_tour(tutor)
    elif args.lab == "wifi":
        run_wifi_lab(tutor)
    elif args.lab == "sdr":
        run_sdr_lab(tutor)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
