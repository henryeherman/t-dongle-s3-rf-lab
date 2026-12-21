#!/usr/bin/env python3
"""Upload signed RF Lab and SDR MCUboot images to /SD:/apps/ over Pigweed RPC."""
import argparse
import pathlib
import sys
import time

import serial

REPO_DIR = pathlib.Path(__file__).resolve().parents[2]
WS = REPO_DIR.parent
sys.path.insert(0, str(REPO_DIR / "tools"))
import dongle_client  # noqa: E402


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--force", action="store_true", help="Upload even if file size matches")
    parser.add_argument("--reset", action="store_true", help="Clean RTS reset before connecting")
    parser.add_argument("--port", default=None, help="Explicit serial port")
    args = parser.parse_args()

    if args.reset:
        port = dongle_client.detect_port(args.port)
        s = serial.Serial(port, 115200, timeout=0.1, write_timeout=1.0)
        s.reset_output_buffer()
        s.reset_input_buffer()
        s.dtr = False
        s.rts = True
        time.sleep(0.05)
        s.rts = False
        s.close()
        time.sleep(2.0)

    targets = [
        (WS / "build-sdr/sdr/zephyr/zephyr.signed.bin", "apps/sdr.bin"),
        (WS / "build/app/zephyr/zephyr.signed.bin", "apps/rflab.bin"),
    ]
    with dongle_client.DongleClient(port=args.port) as c:
        c.set_view("overview")
        existing = {}
        st, entries = c.sd_list("apps")
        if st.ok():
            existing = {e.name: e.size_bytes for e in entries if not e.is_dir}
        for local, remote in targets:
            fname = pathlib.Path(remote).name
            if not args.force and existing.get(fname) == local.stat().st_size:
                print(f"  {remote}: already staged ({local.stat().st_size} B), skipping")
                continue
            t0 = time.time()
            last_kb = [-1]

            def prog(done: int, total: int, nm: str = remote) -> None:
                kb = done // 1024
                if kb >= last_kb[0] + 32 or done == total:
                    last_kb[0] = kb
                    pct = (done * 100) // max(1, total)
                    print(f"\r  {nm}: {pct:3d}% ({kb}/{total // 1024} KB)", end="", flush=True)

            n = c.sd_write(local, remote, progress_cb=prog)
            dt = time.time() - t0
            print(f"  done in {dt:.1f}s ({n / 1024 / max(dt, 0.01):.1f} KB/s)")
        st, entries = c.sd_list("apps")
        print("Staged /SD:/apps:", [(e.name, e.size_bytes) for e in entries])
        c.set_view("pet")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
