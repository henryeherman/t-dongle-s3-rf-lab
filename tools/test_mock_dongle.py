"""Hardware-free integration tests against the virtual PTY MockDongle."""

from __future__ import annotations

import pathlib
import struct
import tempfile
import time

import pytest
import serial

import mock_dongle


def _read_exact_sdr2(ser: serial.Serial, timeout_s: float = 2.0) -> tuple[int, int, int, int, int, list[float]]:
    deadline = time.monotonic() + timeout_s
    buf = bytearray()
    while time.monotonic() < deadline:
        chunk = ser.read(512)
        if chunk:
            buf.extend(chunk)
        idx = buf.find(b"SDR2")
        if idx >= 0:
            if idx > 0:
                del buf[:idx]
            if len(buf) >= 26:
                num_bins = struct.unpack("<H", buf[12:14])[0]
                pkt_len = 24 + num_bins + 2
                if len(buf) >= pkt_len:
                    pkt = bytes(buf[:pkt_len])
                    crc_want = struct.unpack("<H", pkt[-2:])[0]
                    assert mock_dongle.crc16_ccitt(pkt[:-2]) == crc_want
                    start_khz, step_khz, n, rx_gain, flags, seq, floor_qdb, _ = struct.unpack("<IIHBBihH", pkt[4:24])
                    rbw = (flags >> 2) & 0x03
                    bins = [-100.0 + b * 0.25 for b in pkt[24 : 24 + n]]
                    return start_khz, step_khz, rx_gain, rbw, seq, bins
    raise TimeoutError("Did not receive valid SDR2 frame from mock dongle")


def test_mock_sdr2_probe_stream_tune_rbw_and_rflab_swap() -> None:
    with mock_dongle.MockDongle(initial_mode="sdr", enable_rpc=False) as mock:
        with serial.Serial(mock.port_path, 115200, timeout=0.1) as ser:
            ser.write(b"qp")
            time.sleep(0.15)
            resp = ser.read(128)
            assert b"T-DONGLE-SDR2" in resp

            # Start 160-bin SDR2 stream and verify Ch 6 signal > quiet Ch 1
            ser.write(b"B")
            start_khz, step_khz, gain, rbw, seq1, bins = _read_exact_sdr2(ser)
            assert start_khz == 2_402_000
            assert step_khz == 500
            assert gain == 60
            assert rbw == 0
            assert len(bins) == 160
            assert bins[70] > bins[10] + 10.0  # Ch 6 peak vs quiet floor

            # Live narrowband tuning + RBW change + Gain step
            ser.write(b"T2427000,125\nW1G+")
            time.sleep(0.15)
            ser.reset_input_buffer()
            start_khz2, step_khz2, gain2, rbw2, seq2, _ = _read_exact_sdr2(ser)
            assert start_khz2 == 2_427_000
            assert step_khz2 == 125
            assert gain2 == 64
            assert rbw2 == 1
            assert seq2 > seq1

            # Return-swap back to RF Lab mode
            ser.write(b"RFLAB")
            time.sleep(0.15)
            assert mock.mode == "rflab"


def test_mock_rflab_rpc_hunt_ibeacon_and_format_sd() -> None:
    dongle_client = pytest.importorskip("dongle_client")
    with mock_dongle.MockDongle(initial_mode="rflab", enable_rpc=True) as mock:
        assert mock._pb2 is not None, "Pigweed protos required for RF Lab RPC mock test"
        with dongle_client.DongleClient(port=mock.port_path) as c:
            st = c.status()
            assert st.sd_mounted is True
            assert st.active_view == 4

            # Verify Wi-Fi + BLE (including native iBeacon 5:88)
            aps = c.scan_wifi()
            assert len(aps) == 3
            ble = c.scan_ble()
            assert any(d.name == "iBeacon 5:88" and d.vendor == "Apple" for d in ble)

            # Upload multi-target track_ble.txt and verify Hunt BLE lock
            with tempfile.TemporaryDirectory() as td:
                p = pathlib.Path(td) / "track_ble.txt"
                p.write_text("target=Tile-01\ntarget=iBeacon 5:88\nenv=open\n")
                c.sd_write(p, "track_ble.txt")
            c.set_view(9)  # VIEW_HUNT_BLE
            dist = c.distance_estimate()
            assert dist.valid is True
            assert dist.target_label == "iBeacon 5:88"
            assert dist.tx_power_1m_dbm == -59

            # Deleting track_ble.txt auto-falls back from Hunt BLE -> Pet (4)
            res_del = c.sd_delete("track_ble.txt")
            assert res_del.ok is True
            assert c.status().active_view == 4

            # FormatSd clears virtual SD cleanly
            res_fmt = c.sd_format()
            assert res_fmt.ok is True
            assert len(mock.sd_files) == 0
