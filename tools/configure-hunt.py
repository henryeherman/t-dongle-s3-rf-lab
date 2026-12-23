#!/usr/bin/env python3
"""Configure persistent SD-card Hunt & Cell Handoff modes (/SD:/track_wifi.txt & /SD:/track_ble.txt)."""
from __future__ import annotations

import argparse
import pathlib
import sys
import tempfile

APP_DIR = pathlib.Path(__file__).resolve().parents[1]
sys.path.insert(0, str(APP_DIR / "tools"))
import dongle_client  # noqa: E402


def build_hunt_text(targets: list[str], label: str, env: str, tx_1m: int, autostart: bool) -> str:
    lines = ["# T-Dongle S3 persistent Hunt / Cell Handoff target"]
    for t in targets:
        if t.strip():
            lines.append(f"target={t.strip()}")
    if label:
        lines.append(f"label={label}")
    if env:
        lines.append(f"env={env}")
    if tx_1m != 0:
        lines.append(f"tx_power_1m={tx_1m}")
    if autostart:
        lines.append("autostart=1")
    return "\n".join(lines) + "\n"


def main() -> int:
    parser = argparse.ArgumentParser(
        description=__doc__,
        epilog=(
            "Examples:\n"
            "  %(prog)s --ble 'iBeacon 5:88' --env open --autostart\n"
            "  %(prog)s --wifi CELL-A --wifi CELL-B --label 'WiFi Cells' --env open\n"
            "  %(prog)s --clear-ble --clear-wifi\n"
            "  %(prog)s --ble T-Embed-Beacon --out-dir /media/$USER/TDONGLE\n"
        ),
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    parser.add_argument("--port", default=None, help="Explicit serial port (auto-detect if omitted)")
    parser.add_argument(
        "--wifi",
        action="append",
        default=None,
        help="Wi-Fi SSID/BSSID or prefix (repeatable or comma-separated; writes track_wifi.txt)",
    )
    parser.add_argument(
        "--ble",
        action="append",
        default=None,
        help="BLE name/MAC/iBeacon or prefix (repeatable or comma-separated; writes track_ble.txt)",
    )
    parser.add_argument("--label", default="", help="Optional short LCD label")
    parser.add_argument("--env", default="open", choices=["open", "indoor", "dense"], help="Path-loss model (default: open)")
    parser.add_argument("--tx-1m", type=int, default=0, help="Optional 1 m reference dBm (e.g. -59 for BLE, -40 for Wi-Fi)")
    parser.add_argument("--autostart", action="store_true", help="Boot directly into Hunt Mode on power-up")
    parser.add_argument("--clear-wifi", action="store_true", help="Remove /SD:/track_wifi.txt")
    parser.add_argument("--clear-ble", action="store_true", help="Remove /SD:/track_ble.txt")
    parser.add_argument("--out-dir", type=pathlib.Path, default=None, help="Write files locally to a mounted SD/USB directory instead of RPC")
    args = parser.parse_args()

    if not any([args.wifi, args.ble, args.clear_wifi, args.clear_ble]):
        parser.error("Specify at least one of --wifi, --ble, --clear-wifi, or --clear-ble")

    if args.out_dir is not None:
        args.out_dir.mkdir(parents=True, exist_ok=True)
        if args.wifi:
            p = args.out_dir / "track_wifi.txt"
            p.write_text(build_hunt_text(args.wifi, args.label, args.env, args.tx_1m, args.autostart))
            print(f"Wrote {p}")
        if args.ble:
            p = args.out_dir / "track_ble.txt"
            p.write_text(build_hunt_text(args.ble, args.label, args.env, args.tx_1m, args.autostart))
            print(f"Wrote {p}")
        if args.clear_wifi and (args.out_dir / "track_wifi.txt").exists():
            (args.out_dir / "track_wifi.txt").unlink()
            print(f"Deleted {args.out_dir / 'track_wifi.txt'}")
        if args.clear_ble and (args.out_dir / "track_ble.txt").exists():
            (args.out_dir / "track_ble.txt").unlink()
            print(f"Deleted {args.out_dir / 'track_ble.txt'}")
        return 0

    with dongle_client.DongleClient(port=args.port) as c:
        with tempfile.TemporaryDirectory() as td:
            tdp = pathlib.Path(td)
            if args.wifi:
                local = tdp / "track_wifi.txt"
                local.write_text(build_hunt_text(args.wifi, args.label, args.env, args.tx_1m, args.autostart))
                c.sd_write(local, "track_wifi.txt")
                print(f"Uploaded /SD:/track_wifi.txt (target={args.wifi}, env={args.env}, autostart={args.autostart})")
            if args.ble:
                local = tdp / "track_ble.txt"
                local.write_text(build_hunt_text(args.ble, args.label, args.env, args.tx_1m, args.autostart))
                c.sd_write(local, "track_ble.txt")
                print(f"Uploaded /SD:/track_ble.txt (target={args.ble}, env={args.env}, autostart={args.autostart})")
        if args.clear_wifi:
            r = c.sd_delete("track_wifi.txt")
            print(f"Delete track_wifi.txt: {r.message}")
        if args.clear_ble:
            r = c.sd_delete("track_ble.txt")
            print(f"Delete track_ble.txt: {r.message}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
