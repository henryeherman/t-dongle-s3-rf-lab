#!/usr/bin/env python3
"""Diagnostic tool: compare RF Lab Wi-Fi channel occupancy against live app-sdr 2.4 GHz sweeps."""

from __future__ import annotations

import pathlib
import statistics
import struct
import sys
import time

import serial

REPO_DIR = pathlib.Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO_DIR / "tools"))
import dongle_client  # noqa: E402


def crc16_ccitt(data: bytes) -> int:
    crc = 0xFFFF
    for b in data:
        crc ^= b << 8
        for _ in range(8):
            crc = ((crc << 1) ^ 0x1021) & 0xFFFF if (crc & 0x8000) else (crc << 1) & 0xFFFF
    return crc


def main() -> int:
    port = dongle_client.detect_port()
    print(f"Using port {port}")

    # 1. Check if in SDR mode first via harmless 'qp' ping.
    s = serial.Serial(port, 115200, timeout=0.05, write_timeout=1.0)
    s.write(b"qp")
    s.flush()
    time.sleep(0.25)
    resp = s.read(512)
    in_sdr = b"T-DONGLE-SDR" in resp or b"SDR1" in resp

    if not in_sdr:
        s.close()
        print("Dongle is in RF Lab Mode — scanning Wi-Fi APs first...")
        with dongle_client.DongleClient(port=port) as c:
            aps = c.scan_wifi()
            by_ch: dict[int, list[tuple[int, str]]] = {}
            for ap in aps:
                by_ch.setdefault(ap.channel, []).append((ap.rssi, ap.ssid))
            print(f"Found {len(aps)} APs across channels:")
            for ch in sorted(by_ch):
                top = sorted(by_ch[ch], reverse=True)[:3]
                print(f"  Ch {ch:2d} ({2407 + 5*ch} MHz): {len(by_ch[ch])} APs, strongest={top}")
            print("Swapping to apps/sdr.bin (~20s)...")
            r = c.ota_apply_sd("apps/sdr.bin")
            print("  ApplySdUpdate:", r.ok, r.message)
        time.sleep(21.0)
        s = serial.Serial(port, 115200, timeout=0.05, write_timeout=1.0)
        s.write(b"qp")
        s.flush()
        time.sleep(0.25)
        resp = s.read(512)
        print("Post-swap ping:", resp.decode("utf-8", "replace").strip())

    # 2. Capture 60 binary SDR1 frames (~5 seconds).
    s.reset_input_buffer()
    s.write(b"b")
    s.flush()
    buf = bytearray()
    frames: list[list[int]] = []
    t0 = time.monotonic()
    while len(frames) < 60 and (time.monotonic() - t0) < 10.0:
        d = s.read(512)
        if d:
            buf.extend(d)
        while len(buf) >= 96:
            idx = buf.find(b"SDR1")
            if idx < 0:
                del buf[:-3]
                break
            if idx > 0:
                del buf[:idx]
            if len(buf) < 96:
                break
            pkt = bytes(buf[:96])
            crc_want = struct.unpack_from("<H", pkt, 94)[0]
            if crc16_ccitt(pkt[:94]) != crc_want:
                del buf[:1]
                continue
            del buf[:96]
            bins = list(struct.unpack_from("<80b", pkt, 12))
            frames.append(bins)
    s.write(b"q")
    s.flush()
    s.close()

    dt = time.monotonic() - t0
    print(f"\nCaptured {len(frames)} sweeps in {dt:.2f}s ({len(frames)/max(dt,0.01):.1f} FPS)")
    if not frames:
        return 1

    # 3. Summarize per-bin stats and band stats.
    print("\nBand summary (2402..2481 MHz):")
    bands = [
        ("Wi-Fi Ch 1  (2402-2422)", 0, 21),
        ("Wi-Fi Ch 6  (2427-2447)", 25, 46),
        ("Wi-Fi Ch 11 (2452-2472)", 50, 71),
        ("BLE Adv 37  (2402)", 0, 2),
        ("BLE Adv 38  (2426)", 24, 26),
        ("BLE Adv 39  (2479-2481)", 77, 80),
    ]
    for name, a, b in bands:
        vals = [f[i] for f in frames for i in range(a, b)]
        hits_85 = sum(1 for v in vals if v > -85)
        hits_80 = sum(1 for v in vals if v > -80)
        print(
            f"  {name:24s}: med={statistics.median(vals):5.1f} dBm  "
            f"max={max(vals):4d} dBm  > -85dBm: {hits_85:4d}/{len(vals)} ({100*hits_85/len(vals):4.1f}%)  "
            f"> -80dBm: {hits_80:4d}/{len(vals)} ({100*hits_80/len(vals):4.1f}%)"
        )

    print("\nTop 12 hottest 1-MHz bins (by max dBm, then > -85 dBm hit count):")
    per_bin = []
    for i in range(80):
        col = [f[i] for f in frames]
        per_bin.append((max(col), sum(1 for v in col if v > -85), statistics.median(col), 2402 + i))
    for mx, hits, med, freq in sorted(per_bin, reverse=True)[:12]:
        print(f"  {freq} MHz: max={mx:4d} dBm  med={med:5.1f} dBm  hits>-85dBm={hits:2d}/{len(frames)}")

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
