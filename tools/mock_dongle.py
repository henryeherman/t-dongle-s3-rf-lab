#!/usr/bin/env python3
"""Virtual LilyGO T-Dongle S3 simulator over a Linux PTY (/dev/pts/N).

Speaks BOTH firmware protocols over a real pseudo-terminal so you can run
`pytest`, `tools/console.py`, or the native Rust Desktop Studio (`tdongle-gui --port /dev/pts/N`)
with zero physical hardware:

  1. RF Lab Mode: Pigweed HDLC + protobuf RPC (Dongle, Radio, Storage, Hunt/Cell Finder, FormatSd)
  2. SDR2/SDR1 Mode: 186-byte CRC16-CCITT SDR2 & legacy 96-byte SDR1 binary spectrum streams
     with synthetic Wi-Fi Ch 6 bursts, BLE Ch 38, and 2448/2480 MHz spurs.
"""

from __future__ import annotations

import argparse
import math
import os
import pty
import random
import select
import struct
import sys
import termios
import threading
import time
import zlib

APP_DIR = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
if os.path.join(APP_DIR, "tools") not in sys.path:
    sys.path.insert(0, os.path.join(APP_DIR, "tools"))

HDLC_FLAG = 0x7E
HDLC_ESC = 0x7D
HDLC_ADDR_RPC = 0x52  # 'R'
HDLC_CTRL_UI = 0x03


def crc16_ccitt(data: bytes) -> int:
    crc = 0xFFFF
    for b in data:
        crc ^= b << 8
        for _ in range(8):
            crc = ((crc << 1) ^ 0x1021) & 0xFFFF if (crc & 0x8000) else (crc << 1) & 0xFFFF
    return crc


def hash_65599(s: str) -> int:
    h = len(s) & 0xFFFFFFFF
    coeff = 65599
    for ch in s.encode("utf-8"):
        h = (h + coeff * ch) & 0xFFFFFFFF
        coeff = (coeff * 65599) & 0xFFFFFFFF
    return h


def hdlc_encode(address: int, payload: bytes) -> bytes:
    raw = bytes([((address & 0x7F) << 1) | 1, HDLC_CTRL_UI]) + payload
    fcs = zlib.crc32(raw) & 0xFFFFFFFF
    raw_with_fcs = raw + struct.pack("<I", fcs)
    out = bytearray([HDLC_FLAG])
    for b in raw_with_fcs:
        if b in (HDLC_FLAG, HDLC_ESC):
            out.append(HDLC_ESC)
            out.append(b ^ 0x20)
        else:
            out.append(b)
    out.append(HDLC_FLAG)
    return bytes(out)


def _matches_any_filter(haystack: str, filter_list: str) -> bool:
    if not filter_list:
        return True
    hl = haystack.lower()
    tokens = [t.strip().lower() for t in filter_list.split(",") if t.strip()]
    if not tokens:
        return True
    return any(tok in hl for tok in tokens)


class MockDongle:
    """In-process virtual T-Dongle S3 bound to a Linux PTY."""

    def __init__(self, initial_mode: str = "rflab", enable_rpc: bool = True) -> None:
        self.mode = initial_mode  # "rflab" or "sdr"
        self.enable_rpc = enable_rpc
        self._start_time = time.monotonic()
        self._stop_evt = threading.Event()
        self._thread: threading.Thread | None = None

        # Open raw PTY pair
        self._master_fd, self._slave_fd = pty.openpty()
        self.port_path = os.ttyname(self._slave_fd)
        attrs = termios.tcgetattr(self._slave_fd)
        # Put slave into raw mode (no echo, no CRLF translation, no canonical buffering)
        attrs[0] = 0
        attrs[1] = 0
        attrs[2] = (attrs[2] & ~(termios.CSIZE | termios.PARENB)) | termios.CS8 | termios.CREAD | termios.CLOCAL
        attrs[3] = 0
        attrs[6][termios.VMIN] = 1
        attrs[6][termios.VTIME] = 0
        termios.tcsetattr(self._slave_fd, termios.TCSANOW, attrs)

        # RF Lab state
        self.active_view = 4  # VIEW_PET
        self.pet_species = 0
        self.pet_mood = "curious"
        self.led_override = False
        self.led_rgb = (0, 0, 0)
        self.display_message = ""
        self.boot_presses = 0
        self.sd_mounted = True
        self.sd_logging = False
        self.sd_files: dict[str, bytes] = {
            "apps/sdr.bin": b"MOCK_SDR_BIN",
            "apps/rflab.bin": b"MOCK_RFLAB_BIN",
        }
        self._upload_path: str | None = None
        self._upload_buf = bytearray()

        # Distance & Hunt state
        self.dist_kind = 0
        self.dist_env = 0
        self.dist_target = ""
        self.dist_tx_1m = 0
        self.hunt_wifi_target = ""
        self.hunt_ble_target = ""

        # Synthetic RF environment
        self.aps = [
            {"ssid": "CELL-1", "bssid": "AA:BB:CC:00:00:01", "ch": 1, "rssi": -54, "sec": "WPA2-PSK"},
            {"ssid": "CELL-2", "bssid": "AA:BB:CC:00:00:02", "ch": 6, "rssi": -63, "sec": "WPA2-PSK"},
            {"ssid": "Lab-Guest", "bssid": "AA:BB:CC:00:00:03", "ch": 11, "rssi": -78, "sec": "Open"},
        ]
        self.ble_devices = [
            {"name": "iBeacon 5:88", "vendor": "Apple", "addr": "E6:ED:80:24:73:80", "type": "random", "rssi": -51, "pkts": 14, "tx1m": -59},
            {"name": "Tile-01", "vendor": "Tile", "addr": "11:22:33:44:55:66", "type": "public", "rssi": -72, "pkts": 6, "tx1m": -59},
        ]

        # SDR2 / SDR1 state
        self.sdr_stream_ver = 0  # 0=paused, 1=SDR1, 2=SDR2
        self.sdr_start_khz = 2_402_000
        self.sdr_step_khz = 500
        self.sdr_num_bins = 160
        self.sdr_rx_gain = 60
        self.sdr_lcd_mode = 2
        self.sdr_rbw_mode = 0
        self.sdr_seq = 0
        self._sdr_cmd_buf = bytearray()
        self._hdlc_buf = bytearray()
        self._hdlc_esc = False

        # Optional Pigweed proto bindings for RF Lab RPC
        self._pb2 = None
        self._pkt_pb2 = None
        if self.enable_rpc:
            try:
                import dongle_client  # noqa: F401
                from pw_rpc.internal import packet_pb2
                from tdongle import dongle_pb2
                self._pb2 = dongle_pb2
                self._pkt_pb2 = packet_pb2
            except Exception:
                self._pb2 = None
                self._pkt_pb2 = None

    def start(self) -> "MockDongle":
        self._stop_evt.clear()
        self._thread = threading.Thread(target=self._run, daemon=True)
        self._thread.start()
        return self

    def stop(self) -> None:
        self._stop_evt.set()
        if self._thread:
            self._thread.join(timeout=2.0)
            self._thread = None
        for fd in (self._master_fd, self._slave_fd):
            try:
                os.close(fd)
            except OSError:
                pass

    def __enter__(self) -> "MockDongle":
        return self.start()

    def __exit__(self, *args) -> None:
        self.stop()

    def _write_host(self, data: bytes) -> None:
        try:
            os.write(self._master_fd, data)
        except OSError:
            pass

    def _run(self) -> None:
        last_sdr_tx = 0.0
        while not self._stop_evt.is_set():
            timeout = 0.03 if (self.mode == "sdr" and self.sdr_stream_ver > 0) else 0.05
            r, _, _ = select.select([self._master_fd], [], [], timeout)
            if r:
                try:
                    chunk = os.read(self._master_fd, 4096)
                except OSError:
                    break
                if chunk:
                    if self.mode == "sdr":
                        self._handle_sdr_rx(chunk)
                    else:
                        self._handle_rflab_rx(chunk)
            now = time.monotonic()
            if self.mode == "sdr" and self.sdr_stream_ver > 0 and (now - last_sdr_tx) >= 0.05:
                last_sdr_tx = now
                if self.sdr_stream_ver == 2:
                    self._write_host(self.build_sdr2_frame())
                else:
                    self._write_host(self.build_sdr1_frame())

    # ------------------------------------------------------------------
    # SDR2 / SDR1 Engine
    # ------------------------------------------------------------------
    def _synth_dbm(self, freq_mhz: float) -> float:
        base = -88.0 + random.uniform(-1.0, 1.0)
        # Wi-Fi Ch 6 hump (2427..2447 MHz)
        if 2427.0 <= freq_mhz <= 2447.0:
            dist = abs(freq_mhz - 2437.0) / 10.0
            base = max(base, -62.0 - 12.0 * dist * dist + random.uniform(-2.0, 3.0))
        # BLE Ch 38 spike at 2426 MHz
        if abs(freq_mhz - 2426.0) <= 0.6:
            base = max(base, -56.0 + random.uniform(-1.5, 1.5))
        # Fixed ESP32 clock spurs at 2448 & 2480 MHz
        if abs(freq_mhz - 2448.0) <= 0.35 or abs(freq_mhz - 2480.0) <= 0.35:
            base = max(base, -70.0)
        return max(-100.0, min(-36.25, base))

    def build_sdr2_frame(self) -> bytes:
        self.sdr_seq += 1
        n = self.sdr_num_bins
        bins = []
        for i in range(n):
            f_mhz = (self.sdr_start_khz + i * self.sdr_step_khz) / 1000.0
            dbm = self._synth_dbm(f_mhz)
            q = int(round((dbm + 100.0) * 4.0))
            bins.append(max(0, min(255, q)))
        floor_qdb = int(round(-88.0 * 4.0))
        flags = (self.sdr_lcd_mode & 0x03) | ((self.sdr_rbw_mode & 0x03) << 2)
        hdr = struct.pack(
            "<4sIIHBBIIhH",
            b"SDR2",
            self.sdr_start_khz,
            self.sdr_step_khz,
            n,
            self.sdr_rx_gain,
            flags,
            self.sdr_seq,
            0,  # placeholder replaced below
            floor_qdb,
            0,
        )
        # Exact 24-byte header matching sdr/src/main.c & worker.rs
        hdr = (
            b"SDR2"
            + struct.pack(
                "<IIHBBihH",
                self.sdr_start_khz,
                self.sdr_step_khz,
                n,
                self.sdr_rx_gain,
                flags,
                self.sdr_seq,
                floor_qdb,
                0,
            )
        )
        body = hdr + bytes(bins)
        crc = crc16_ccitt(body)
        return body + struct.pack("<H", crc)

    def build_sdr1_frame(self) -> bytes:
        self.sdr_seq += 1
        bins = []
        for i in range(80):
            dbm = int(round(self._synth_dbm(2402.0 + i)))
            bins.append(max(-120, min(-20, dbm)) & 0xFF)
        body = (
            b"SDR1"
            + struct.pack("<HBBI", 2402, 80, self.sdr_rx_gain, self.sdr_seq)
            + bytes(bins)
            + bytes([self.sdr_lcd_mode, 0])
        )
        crc = crc16_ccitt(body)
        return body + struct.pack("<H", crc)

    def _handle_sdr_rx(self, chunk: bytes) -> None:
        self._sdr_cmd_buf.extend(chunk)
        # Check for RFLAB return-swap sequence
        if b"RFLAB" in self._sdr_cmd_buf:
            self._sdr_cmd_buf.clear()
            self.sdr_stream_ver = 0
            self.mode = "rflab"
            return

        # Process line-oriented T<start>,<step>\n commands first
        while b"T" in self._sdr_cmd_buf and b"\n" in self._sdr_cmd_buf:
            t_idx = self._sdr_cmd_buf.find(b"T")
            nl_idx = self._sdr_cmd_buf.find(b"\n", t_idx)
            if nl_idx == -1:
                break
            cmd = self._sdr_cmd_buf[t_idx + 1 : nl_idx].decode("ascii", "ignore").strip()
            del self._sdr_cmd_buf[t_idx : nl_idx + 1]
            parts = cmd.split(",")
            if len(parts) == 2 and parts[0].isdigit() and parts[1].isdigit():
                self.sdr_start_khz = max(2_400_000, min(2_485_000, int(parts[0])))
                self.sdr_step_khz = max(16, min(1000, int(parts[1])))

        # Single-byte / 2-byte SDR commands
        i = 0
        buf = bytes(self._sdr_cmd_buf)
        self._sdr_cmd_buf.clear()
        while i < len(buf):
            c = chr(buf[i])
            if c == "q":
                self.sdr_stream_ver = 0
            elif c == "p":
                self._write_host(b"T-DONGLE-SDR2\r\n")
            elif c == "B":
                self.sdr_stream_ver = 2
            elif c == "b":
                self.sdr_stream_ver = 1
            elif c == "W" and i + 1 < len(buf) and chr(buf[i + 1]) in "012":
                self.sdr_rbw_mode = int(chr(buf[i + 1]))
                i += 1
            elif c == "G" and i + 1 < len(buf) and chr(buf[i + 1]) in "+-":
                delta = 4 if chr(buf[i + 1]) == "+" else -4
                self.sdr_rx_gain = max(0, min(76, self.sdr_rx_gain + delta))
                i += 1
            elif c == "L":
                self.sdr_lcd_mode = (self.sdr_lcd_mode + 1) % 3
            elif c == "T":
                # Incomplete T<start>,<step>\n — keep in buffer
                self._sdr_cmd_buf.extend(buf[i:])
                break
            i += 1

    # ------------------------------------------------------------------
    # RF Lab Pigweed HDLC RPC Engine
    # ------------------------------------------------------------------
    def _reload_hunt_files(self) -> None:
        def parse_targets(data: bytes | None) -> str:
            if not data:
                return ""
            toks = []
            for raw in data.decode("utf-8", "ignore").splitlines():
                line = raw.strip()
                if not line or line.startswith("#") or line.startswith(";"):
                    continue
                if "=" not in line:
                    toks.append(line)
                else:
                    k, v = (x.strip() for x in line.split("=", 1))
                    if k in ("target", "ssid", "mac", "name") and v:
                        toks.append(v)
            return ",".join(toks)

        self.hunt_wifi_target = parse_targets(self.sd_files.get("track_wifi.txt"))
        self.hunt_ble_target = parse_targets(self.sd_files.get("track_ble.txt"))
        if self.active_view == 8 and not self.hunt_wifi_target:
            self.active_view = 4
        if self.active_view == 9 and not self.hunt_ble_target:
            self.active_view = 4

    def _send_rpc(self, pkt_type: int, svc: int, meth: int, call_id: int, payload: bytes = b"", status: int = 0) -> None:
        pkt = self._pkt_pb2.RpcPacket(
            type=pkt_type,
            channel_id=1,
            service_id=svc,
            method_id=meth,
            call_id=call_id,
            payload=payload,
            status=status,
        )
        self._write_host(hdlc_encode(HDLC_ADDR_RPC, pkt.SerializeToString()))

    def _handle_rflab_rx(self, chunk: bytes) -> None:
        if self._pb2 is None or self._pkt_pb2 is None:
            return
        for b in chunk:
            if b == HDLC_FLAG:
                if len(self._hdlc_buf) >= 6:
                    raw = bytes(self._hdlc_buf)
                    data = raw[:-4]
                    want_crc = struct.unpack("<I", raw[-4:])[0]
                    if (zlib.crc32(data) & 0xFFFFFFFF) == want_crc and len(data) >= 2:
                        addr = data[0] >> 1
                        if addr == HDLC_ADDR_RPC:
                            self._dispatch_rpc(data[2:])
                self._hdlc_buf.clear()
                self._hdlc_esc = False
            elif b == HDLC_ESC:
                self._hdlc_esc = True
            else:
                self._hdlc_buf.append(b ^ 0x20 if self._hdlc_esc else b)
                self._hdlc_esc = False

    def _dispatch_rpc(self, payload: bytes) -> None:
        pb = self._pb2
        pt = self._pkt_pb2.PacketType
        pkt = self._pkt_pb2.RpcPacket()
        pkt.ParseFromString(payload)
        if pkt.type not in (pt.REQUEST, pt.CLIENT_STREAM, pt.CLIENT_REQUEST_COMPLETION):
            return

        svc, meth, cid = pkt.service_id, pkt.method_id, pkt.call_id
        SVC_DONGLE = hash_65599("tdongle.Dongle")
        SVC_RADIO = hash_65599("tdongle.Radio")
        SVC_STORAGE = hash_65599("tdongle.Storage")

        if svc == SVC_DONGLE:
            if meth == hash_65599("GetStatus"):
                resp = pb.StatusResponse(
                    uptime_ms=int((time.monotonic() - self._start_time) * 1000),
                    boot_presses=self.boot_presses,
                    ipv4="192.168.1.42",
                    led_override=self.led_override,
                    led_r=self.led_rgb[0],
                    led_g=self.led_rgb[1],
                    led_b=self.led_rgb[2],
                    display_message=self.display_message,
                    active_view=self.active_view,
                    pet_species=self.pet_species,
                    pet_mood=self.pet_mood,
                    sd_mounted=self.sd_mounted,
                    sd_logging=self.sd_logging,
                )
                self._send_rpc(pt.RESPONSE, svc, meth, cid, resp.SerializeToString())
            elif meth == hash_65599("SetLed"):
                req = pb.SetLedRequest()
                req.ParseFromString(pkt.payload)
                self.led_override = req.override_enabled
                self.led_rgb = (req.r, req.g, req.b)
                self._send_rpc(pt.RESPONSE, svc, meth, cid)
            elif meth == hash_65599("DisplayMessage"):
                req = pb.DisplayMessageRequest()
                req.ParseFromString(pkt.payload)
                self.display_message = req.text
                self._send_rpc(pt.RESPONSE, svc, meth, cid)
            elif meth == hash_65599("SetView"):
                req = pb.SetViewRequest()
                req.ParseFromString(pkt.payload)
                self.active_view = req.view
                self._send_rpc(pt.RESPONSE, svc, meth, cid)
            elif meth == hash_65599("SetPet"):
                req = pb.SetPetRequest()
                req.ParseFromString(pkt.payload)
                self.pet_species = req.species
                if req.boop:
                    self.pet_mood = "happy"
                self._send_rpc(pt.RESPONSE, svc, meth, cid)
            elif meth == hash_65599("ExecShell"):
                req = pb.ExecShellRequest()
                req.ParseFromString(pkt.payload)
                resp = pb.ExecShellResponse(exit_code=0, output=f"mock-shell: {req.command}\n")
                self._send_rpc(pt.RESPONSE, svc, meth, cid, resp.SerializeToString())
            elif meth == hash_65599("CaptureScreen"):
                row_bytes = bytes([0x07, 0xE0] * 160) * 16  # 16 green rows per chunk
                for y in range(0, 80, 16):
                    c = pb.ScreenChunk(width=160, height=80, y_offset=y, rows=16, rgb565_be=row_bytes)
                    self._send_rpc(pt.SERVER_STREAM, svc, meth, cid, c.SerializeToString())
                self._send_rpc(pt.RESPONSE, svc, meth, cid)
            return

        if svc == SVC_RADIO:
            if meth == hash_65599("ScanWifi"):
                for ap in self.aps:
                    info = pb.ApInfo(
                        ssid=ap["ssid"], bssid=ap["bssid"], channel=ap["ch"],
                        rssi=ap["rssi"], security=ap["sec"],
                    )
                    self._send_rpc(pt.SERVER_STREAM, svc, meth, cid, info.SerializeToString())
                self._send_rpc(pt.RESPONSE, svc, meth, cid)
            elif meth == hash_65599("ScanBle"):
                for d in self.ble_devices:
                    info = pb.BleDevice(
                        addr=d["addr"], addr_type=d["type"], rssi=d["rssi"],
                        name=d["name"], vendor=d["vendor"], packets=d["pkts"],
                    )
                    self._send_rpc(pt.SERVER_STREAM, svc, meth, cid, info.SerializeToString())
                self._send_rpc(pt.RESPONSE, svc, meth, cid)
            elif meth == hash_65599("SetDistanceConfig"):
                req = pb.DistanceConfigRequest()
                req.ParseFromString(pkt.payload)
                self.dist_kind = req.target_kind
                self.dist_env = req.env
                self.dist_target = req.target
                self.dist_tx_1m = req.tx_power_1m_dbm
                self._send_rpc(pt.RESPONSE, svc, meth, cid)
            elif meth == hash_65599("GetDistanceEstimate"):
                eff_kind = self.dist_kind
                eff_target = self.dist_target
                if self.active_view == 8 and self.hunt_wifi_target:
                    eff_kind, eff_target = 1, self.hunt_wifi_target
                elif self.active_view == 9 and self.hunt_ble_target:
                    eff_kind, eff_target = 2, self.hunt_ble_target
                resp = pb.DistanceEstimate(valid=False, rssi_raw=-100)
                if eff_kind == 2:
                    for d in self.ble_devices:
                        if (_matches_any_filter(d["name"], eff_target)
                                or _matches_any_filter(d["vendor"], eff_target)
                                or _matches_any_filter(d["addr"], eff_target)):
                            resp = pb.DistanceEstimate(
                                valid=True, is_ble=True, target_label=d["name"],
                                target_addr=d["addr"], rssi_raw=d["rssi"],
                                rssi_ema_x10=d["rssi"] * 10, distance_cm=42,
                                min_distance_cm=25, max_distance_cm=80,
                                tx_power_1m_dbm=d["tx1m"], path_loss_n_x10=20,
                                env="open", zone="immediate", trend="steady", samples=5,
                            )
                            break
                else:
                    for ap in self.aps:
                        if (_matches_any_filter(ap["ssid"], eff_target)
                                or _matches_any_filter(ap["bssid"], eff_target)):
                            resp = pb.DistanceEstimate(
                                valid=True, is_ble=False, target_label=ap["ssid"],
                                target_addr=ap["bssid"], rssi_raw=ap["rssi"],
                                rssi_ema_x10=ap["rssi"] * 10, distance_cm=320,
                                min_distance_cm=180, max_distance_cm=550,
                                tx_power_1m_dbm=-40, path_loss_n_x10=20,
                                env="open", zone="near", trend="steady", samples=5,
                            )
                            break
                self._send_rpc(pt.RESPONSE, svc, meth, cid, resp.SerializeToString())
            elif meth == hash_65599("GetChannelReport"):
                chans = [pb.ChannelStats(channel=c, ap_count=1 if c in (1, 6, 11) else 0) for c in range(1, 14)]
                rep = pb.ChannelReport(channels=chans, best_channel=11, total_aps=len(self.aps))
                self._send_rpc(pt.RESPONSE, svc, meth, cid, rep.SerializeToString())
            return

        if svc == SVC_STORAGE:
            if meth == hash_65599("GetInfo"):
                resp = pb.StorageInfo(mounted=self.sd_mounted, total_mb=8192, free_mb=8100, logging_enabled=self.sd_logging)
                self._send_rpc(pt.RESPONSE, svc, meth, cid, resp.SerializeToString())
            elif meth == hash_65599("WriteFileChunk"):
                req = pb.SdWriteChunkRequest()
                req.ParseFromString(pkt.payload)
                if req.offset == 0:
                    self.sd_files[req.path] = req.data
                else:
                    cur = bytearray(self.sd_files.get(req.path, b""))
                    cur.extend(req.data)
                    self.sd_files[req.path] = bytes(cur)
                if req.path in ("track_wifi.txt", "track_ble.txt"):
                    self._reload_hunt_files()
                resp = pb.SdActionResponse(ok=True, message=f"Wrote {len(req.data)} B")
                self._send_rpc(pt.RESPONSE, svc, meth, cid, resp.SerializeToString())
            elif meth == hash_65599("UploadFile"):
                if pkt.type in (pt.REQUEST, pt.CLIENT_STREAM):
                    req = pb.SdUploadChunk()
                    req.ParseFromString(pkt.payload)
                    if req.offset == 0 and req.path:
                        self._upload_path = req.path
                        self._upload_buf = bytearray()
                    self._upload_buf.extend(req.data)
                    ack = pb.SdUploadAck(ok=True, bytes_written=len(self._upload_buf), message="OK")
                    self._send_rpc(pt.SERVER_STREAM, svc, meth, cid, ack.SerializeToString())
                    if req.eof and self._upload_path:
                        self.sd_files[self._upload_path] = bytes(self._upload_buf)
                        if self._upload_path in ("track_wifi.txt", "track_ble.txt"):
                            self._reload_hunt_files()
                        self._send_rpc(pt.RESPONSE, svc, meth, cid)
                elif pkt.type == pt.CLIENT_REQUEST_COMPLETION:
                    self._send_rpc(pt.RESPONSE, svc, meth, cid)
            elif meth == hash_65599("ReadFile"):
                req = pb.SdPathRequest()
                req.ParseFromString(pkt.payload)
                data = self.sd_files.get(req.path, b"")
                for off in range(0, max(1, len(data)), 256):
                    part = data[off : off + 256]
                    eof = (off + len(part)) >= len(data)
                    chunk = pb.SdFileChunk(offset=off, data=part, eof=eof)
                    self._send_rpc(pt.SERVER_STREAM, svc, meth, cid, chunk.SerializeToString())
                self._send_rpc(pt.RESPONSE, svc, meth, cid)
            elif meth == hash_65599("DeleteFile"):
                req = pb.SdPathRequest()
                req.ParseFromString(pkt.payload)
                existed = req.path in self.sd_files
                self.sd_files.pop(req.path, None)
                if req.path in ("track_wifi.txt", "track_ble.txt"):
                    self._reload_hunt_files()
                resp = pb.SdActionResponse(
                    ok=existed,
                    message=f"Deleted {req.path}" if existed else "Not found (-2)",
                )
                self._send_rpc(pt.RESPONSE, svc, meth, cid, resp.SerializeToString())
            elif meth == hash_65599("FormatSd"):
                self.sd_files.clear()
                self._reload_hunt_files()
                resp = pb.SdActionResponse(ok=True, message="Formatted 8192 MiB FAT32")
                self._send_rpc(pt.RESPONSE, svc, meth, cid, resp.SerializeToString())
            elif meth == hash_65599("ApplySdUpdate"):
                req = pb.SdPathRequest()
                req.ParseFromString(pkt.payload)
                resp = pb.OtaResponse(ok=True, message=f"Swapping to {req.path}")
                self._send_rpc(pt.RESPONSE, svc, meth, cid, resp.SerializeToString())
                if "sdr" in req.path:
                    self.mode = "sdr"
                    self.sdr_stream_ver = 0
            elif meth == hash_65599("ListFiles"):
                for name, data in sorted(self.sd_files.items()):
                    ent = pb.SdFileEntry(name=name, is_dir=False, size_bytes=len(data))
                    self._send_rpc(pt.SERVER_STREAM, svc, meth, cid, ent.SerializeToString())
                self._send_rpc(pt.RESPONSE, svc, meth, cid)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--mode", choices=["rflab", "sdr"], default="rflab", help="Initial firmware mode")
    args = parser.parse_args()
    with MockDongle(initial_mode=args.mode) as mock:
        print(f"Mock T-Dongle S3 ({args.mode}) listening on: {mock.port_path}", flush=True)
        print("Connect Rust Studio: ./app/gui/target/release/tdongle-gui --port " + mock.port_path, flush=True)
        try:
            while True:
                time.sleep(1.0)
        except KeyboardInterrupt:
            return 0


if __name__ == "__main__":
    raise SystemExit(main())
