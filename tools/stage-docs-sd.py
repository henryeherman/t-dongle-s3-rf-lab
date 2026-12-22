#!/usr/bin/env python3
"""Upload the offline RF Lab HTML tutorials, markdown guides, and images to /SD:/RF_Lab/."""
from __future__ import annotations

import argparse
import pathlib
import sys
import time

APP_DIR = pathlib.Path(__file__).resolve().parents[1]
sys.path.insert(0, str(APP_DIR / "tools"))
import dongle_client  # noqa: E402


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", default=None, help="Explicit serial port")
    args = parser.parse_args()

    docs = APP_DIR / "docs"
    files: list[tuple[pathlib.Path, str]] = [
        (docs / "index.html", "RF_Lab/index.html"),
        (docs / "sdr.html", "RF_Lab/sdr.html"),
        (docs / "symbols.html", "RF_Lab/symbols.html"),
        (docs / "math.html", "RF_Lab/math.html"),
        (docs / "EXPLORER_GUIDE.md", "RF_Lab/EXPLORER_GUIDE.md"),
        (docs / "RF_PHY_LAB.md", "RF_Lab/RF_PHY_LAB.md"),
    ]
    img_dir = docs / "images"
    if img_dir.is_dir():
        for img in sorted(img_dir.iterdir()):
            if img.is_file():
                files.append((img, f"RF_Lab/images/{img.name}"))

    total_bytes = 0
    t_all = time.monotonic()
    with dongle_client.DongleClient(port=args.port) as c:
        for local, remote in files:
            if not local.exists():
                continue
            t0 = time.monotonic()
            n = c.sd_write(local, remote)
            dt = time.monotonic() - t0
            total_bytes += n
            print(f"  {remote:45s} {n:7d} B  ({dt:.2f}s, {n/1024/max(dt,0.01):.1f} KB/s)")
    dt_all = time.monotonic() - t_all
    print(f"Done: uploaded {len(files)} files ({total_bytes/1024:.1f} KB) in {dt_all:.2f}s ({total_bytes/1024/max(dt_all,0.01):.1f} KB/s)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
