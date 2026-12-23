"""Live integration tests for tdongle.Dongle Pigweed RPC handlers."""

from __future__ import annotations

import subprocess
import sys
import time

import pytest
import serial

from dongle_client import DongleClient, detect_port, dongle_pb2, wait_for_port
from pw_status import Status


def test_get_status_advances_uptime(dongle: DongleClient) -> None:
    s1 = dongle.status()
    assert s1.uptime_ms > 0
    time.sleep(0.15)
    s2 = dongle.status()
    assert s2.uptime_ms > s1.uptime_ms


def test_set_led_override_and_rainbow(dongle: DongleClient) -> None:
    assert dongle.set_led(12, 24, 36, override_enabled=True) is Status.OK
    st = dongle.status()
    assert st.led_override is True
    assert (st.led_r, st.led_g, st.led_b) == (12, 24, 36)

    assert dongle.led_rainbow() is Status.OK
    st2 = dongle.status()
    assert st2.led_override is False


def test_display_message_and_clear(dongle: DongleClient) -> None:
    assert dongle.display_message("RPC Test OK") is Status.OK
    assert dongle.status().display_message == "RPC Test OK"

    assert dongle.display_message("") is Status.OK
    assert dongle.status().display_message == ""


def test_set_view_cycles_all_views(dongle: DongleClient) -> None:
    for name, expected in [
        ("pet", dongle_pb2.VIEW_PET),
        ("channels", dongle_pb2.VIEW_CHANNELS),
        ("waterfall", dongle_pb2.VIEW_WATERFALL),
        ("aps", dongle_pb2.VIEW_APS),
        ("link", dongle_pb2.VIEW_LINK),
        ("distance", dongle_pb2.VIEW_DISTANCE),
        ("ble", dongle_pb2.VIEW_BLE),
        ("overview", dongle_pb2.VIEW_OVERVIEW),
        ("pet", dongle_pb2.VIEW_PET),
    ]:
        assert dongle.set_view(name) is Status.OK
        assert dongle.status().active_view == expected


def test_pet_species_and_boop(dongle: DongleClient) -> None:
    assert dongle.set_view("pet") is Status.OK
    assert dongle.set_pet("kitten", boop=True) is Status.OK
    time.sleep(0.3)
    st_k = dongle.status()
    assert st_k.pet_species == dongle_pb2.PET_KITTEN
    assert st_k.pet_mood == "booped"
    _, _, rgb_kitten = dongle.capture_screen()

    assert dongle.set_pet("puppy", boop=True) is Status.OK
    time.sleep(0.3)
    st_p = dongle.status()
    assert st_p.pet_species == dongle_pb2.PET_PUPPY
    assert st_p.pet_mood == "booped"
    _, _, rgb_puppy = dongle.capture_screen()

    assert rgb_kitten != rgb_puppy
    assert dongle.set_pet("kitten", boop=False) is Status.OK


def test_capture_screen_returns_rgb888_framebuffer(dongle: DongleClient) -> None:
    assert dongle.set_view("overview") is Status.OK
    time.sleep(0.15)
    w, h, rgb_overview = dongle.capture_screen()
    assert (w, h) == (160, 80)
    assert len(rgb_overview) == 160 * 80 * 3
    # Top title bar should be lit (non-black).
    assert any(b > 0 for b in rgb_overview[: 160 * 16 * 3])

    assert dongle.set_view("channels") is Status.OK
    time.sleep(0.15)
    w2, h2, rgb_channels = dongle.capture_screen()
    assert (w2, h2) == (160, 80)
    assert rgb_channels != rgb_overview
    assert dongle.set_view("overview") is Status.OK


def test_radio_scan_wifi_streams_aps(dongle: DongleClient) -> None:
    aps = dongle.scan_wifi()
    assert len(aps) >= 1, "Expected at least one visible 2.4 GHz AP"
    # Results should be sorted strongest RSSI first and have valid fields.
    rssis = [ap.rssi for ap in aps]
    assert rssis == sorted(rssis, reverse=True)
    for ap in aps:
        assert 1 <= ap.channel <= 14
        assert -120 <= ap.rssi <= 0
        assert len(ap.bssid) == 17


def test_aps_view_smoothly_scrolls(dongle: DongleClient) -> None:
    aps = dongle.scan_wifi()
    if len(aps) <= 4:
        pytest.skip("Need >4 visible APs to test AP list scrolling")

    assert dongle.set_view("aps") is Status.OK
    time.sleep(0.2)
    _, _, frame_top = dongle.capture_screen()

    # Wait past the 2.0 s top dwell + ~1.5 s of smooth scrolling.
    time.sleep(3.5)
    _, _, frame_scrolled = dongle.capture_screen()

    assert frame_scrolled != frame_top, "Expected APs view framebuffer to scroll"
    assert dongle.set_view("pet") is Status.OK


def test_waterfall_view_renders_and_cascades(dongle: DongleClient) -> None:
    assert dongle.set_view("waterfall") is Status.OK
    dongle.scan_wifi()
    time.sleep(0.15)
    w1, h1, frame1 = dongle.capture_screen()
    assert (w1, h1) == (160, 80)

    # Run another sweep and verify the waterfall cascades downward.
    dongle.scan_wifi()
    time.sleep(0.15)
    _, _, frame2 = dongle.capture_screen()
    assert frame2 != frame1, "Expected waterfall framebuffer to cascade after new scan"
    assert dongle.set_view("pet") is Status.OK


def test_distance_estimator_config_and_radar_view(dongle: DongleClient) -> None:
    dongle.scan_wifi()
    assert dongle.set_distance_config(target_kind="auto", env="indoor") is Status.OK
    est_indoor = dongle.distance_estimate()
    assert est_indoor.valid is True
    assert est_indoor.distance_cm >= 20
    assert est_indoor.min_distance_cm <= est_indoor.distance_cm <= est_indoor.max_distance_cm
    assert est_indoor.env == "indoor"
    assert est_indoor.zone in ("immediate", "near", "mid", "far")

    # Switching to open space (lower path-loss exponent n=2.0) should increase
    # estimated distance for the same RSSI below P1m.
    assert dongle.set_distance_config(target_kind="auto", env="open") is Status.OK
    est_open = dongle.distance_estimate()
    assert est_open.valid is True
    assert est_open.env == "open"
    assert est_open.path_loss_n_x10 < est_indoor.path_loss_n_x10

    # Verify Distance view renders cleanly on the LCD.
    assert dongle.set_view("distance") is Status.OK
    time.sleep(0.2)
    w, h, rgb = dongle.capture_screen()
    assert (w, h) == (160, 80)
    assert any(b > 0 for b in rgb)

    # Restore default indoor preset and pet view.
    assert dongle.set_distance_config(target_kind="auto", env="indoor") is Status.OK
    assert dongle.set_view("pet") is Status.OK


def test_radio_channel_report(dongle: DongleClient) -> None:
    rep = dongle.channel_report()
    assert len(rep.channels) == 13
    assert [c.channel for c in rep.channels] == list(range(1, 14))
    assert rep.best_channel in (1, 6, 11)
    assert rep.total_aps >= 1
    assert sum(c.ap_count for c in rep.channels) == rep.total_aps


def test_radio_link_quality_and_lan_scan(dongle: DongleClient) -> None:
    lq = dongle.link_quality()
    st, hosts = dongle.scan_lan()
    if lq.connected and lq.ipv4:
        assert st is Status.OK
        assert len(hosts) >= 1
    else:
        assert st is Status.FAILED_PRECONDITION
        assert hosts == []


def test_radio_scan_ble_streams_devices(dongle: DongleClient) -> None:
    devs = dongle.scan_ble()
    # Even in a quiet room, ScanBle must succeed cleanly; if devices are
    # present verify RSSI sort order and address formatting.
    rssis = [d.rssi for d in devs]
    assert rssis == sorted(rssis, reverse=True)
    for d in devs:
        assert len(d.addr) == 17
        assert d.addr_type in ("public", "random")
        assert -120 <= d.rssi <= 0
        assert d.packets >= 1


def test_exec_shell_wifi_status_and_net_iface(dongle: DongleClient) -> None:
    wifi = dongle.exec_shell("wifi status")
    assert wifi.exit_code == 0
    assert "Status:" in wifi.output

    iface = dongle.exec_shell("net iface")
    assert iface.exit_code == 0
    assert "wlan0" in iface.output


def test_exec_shell_invalid_command(dongle: DongleClient) -> None:
    res = dongle.exec_shell("definitely_not_a_shell_command")
    assert res.exit_code != 0


def test_device_logs_arrive_over_hdlc(dongle: DongleClient) -> None:
    dongle.clear_logs()
    marker = "LogCheck123"
    assert dongle.display_message(marker) is Status.OK

    deadline = time.time() + 2.0
    while time.time() < deadline:
        if any(marker in line for line in dongle.get_logs()):
            break
        time.sleep(0.05)

    assert any(marker in line for line in dongle.get_logs()), (
        f"Expected HDLC log containing {marker!r}, got: {dongle.get_logs()}"
    )
    assert dongle.display_message("") is Status.OK


def _read_until(ser: serial.Serial, needle: bytes, timeout_s: float = 3.0) -> bytes:
    deadline = time.time() + timeout_s
    buf = bytearray()
    while time.time() < deadline:
        chunk = ser.read(4096)
        if chunk:
            buf.extend(chunk)
            if needle in buf:
                break
        else:
            time.sleep(0.02)
    return bytes(buf)


def test_storage_sd_end_to_end(dongle: DongleClient) -> None:
    info = dongle.sd_info()
    if not info.mounted:
        pytest.skip(f"No microSD card inserted ({info.last_error or 'unmounted'})")

    assert info.total_mb > 0
    assert info.free_mb <= info.total_mb

    # 1. Save and reload config.ini, then read it back over RPC.
    save_res = dongle.sd_save_config()
    assert save_res.ok, save_res.message
    st_cfg, cfg_bytes = dongle.sd_read("config.ini")
    assert st_cfg is Status.OK
    assert b"pet=" in cfg_bytes and b"view=" in cfg_bytes
    load_res = dongle.sd_load_config()
    assert load_res.ok, load_res.message

    # 2. Log one RF snapshot to CSV and verify header + rows over RPC.
    log_info = dongle.sd_log_now()
    assert log_info.active_log_file.startswith("logs/rf_")
    assert log_info.log_entries >= 1
    st_log, csv_bytes = dongle.sd_read(log_info.active_log_file)
    assert st_log is Status.OK
    assert csv_bytes.startswith(b"uptime_s,type,label,addr,channel,rssi_dbm,extra\n")

    # 3. Snap a 24-bit BMP screenshot and verify its BMP header & size (38,454 B).
    shot = dongle.sd_screenshot()
    assert shot.ok, shot.error
    assert shot.size_bytes == 38454
    st_bmp, bmp_bytes = dongle.sd_read(shot.path)
    assert st_bmp is Status.OK
    assert len(bmp_bytes) == 38454
    assert bmp_bytes[:2] == b"BM"

    # 4. List root and clean up our test screenshot so we don't clutter the card.
    st_ls, entries = dongle.sd_list("")
    assert st_ls is Status.OK
    names = {e.name for e in entries}
    assert "config.ini" in names and "logs" in names and "shots" in names
    del_res = dongle.sd_delete(shot.path)
    assert del_res.ok, del_res.message


def test_multi_target_cell_finder_and_hunt_mode(dongle: DongleClient) -> None:
    """Verifies multi-select Cell Finder SD files, Hunt views, and >32B RPC targets."""
    info = dongle.sd_info()
    if not info.mounted:
        pytest.skip("microSD card not mounted; skipping Hunt / Cell Finder test")

    aps = dongle.scan_wifi()
    ble = dongle.scan_ble()
    if len(aps) < 2:
        pytest.skip("Need at least 2 visible Wi-Fi APs to test multi-target Cell Finder")

    # Preserve any user-configured track_wifi.txt / track_ble.txt on the SD card.
    saved: dict[str, bytes | None] = {}
    for fname in ("track_wifi.txt", "track_ble.txt"):
        st, raw = dongle.sd_read(fname)
        saved[fname] = raw if st is Status.OK else None

    try:
        t1, t2 = aps[0].bssid, aps[1].bssid

        # 1. Multi-line target= file (exact Rust Studio & Web Studio Cell Finder format)
        wifi_txt = (
            "# Cell Finder live test\n"
            "target=NONEXISTENT_CELL_99\n"
            f"target={t2}\n"
            f"target={t1}\n"
            "label=WiFi Cells\n"
            "env=open\n"
        ).encode()
        res = dongle.storage.WriteFileChunk(path="track_wifi.txt", offset=0, data=wifi_txt)
        assert res.status is Status.OK and res.response.ok
        assert dongle.set_view("hunt_wifi") is Status.OK
        assert dongle.status().active_view == dongle_pb2.VIEW_HUNT_WIFI
        time.sleep(0.3)
        dongle.scan_wifi()
        time.sleep(0.3)
        est = dongle.distance_estimate()
        assert est.valid and not est.is_ble
        assert est.target_addr.upper() in (t1.upper(), t2.upper())

        # 2. Exact-256-byte WriteFileChunk + 0-byte EOF marker
        exact_256 = f"# {'X' * 190}\ntarget={t2}\nenv=indoor\n"
        exact_256 = exact_256 + " " * (256 - len(exact_256) - 1) + "\n"
        assert len(exact_256.encode()) == 256
        r1 = dongle.storage.WriteFileChunk(path="track_wifi.txt", offset=0, data=exact_256.encode())
        r2 = dongle.storage.WriteFileChunk(path="track_wifi.txt", offset=256, data=b"")
        assert r1.status is Status.OK and r1.response.ok
        assert r2.status is Status.OK and r2.response.ok
        time.sleep(1.1)
        dongle.scan_wifi()
        time.sleep(0.3)
        est2 = dongle.distance_estimate()
        assert est2.valid and est2.target_addr.upper() == t2.upper()
        assert est2.env == "indoor"

        # 3. Comma-separated + multi-line BLE Hunt file (if >=2 BLE devices visible)
        if len(ble) >= 2:
            b1, b2 = ble[0].addr, ble[1].addr
            ble_txt = (
                "# BLE Cell Finder live test\n"
                f"target=NO_SUCH_BEACON, {b2}\n"
                f"target={b1}\n"
                "label=BLE Cells\n"
                "env=open\n"
            ).encode()
            rb = dongle.storage.WriteFileChunk(path="track_ble.txt", offset=0, data=ble_txt)
            assert rb.status is Status.OK and rb.response.ok
            assert dongle.set_view("hunt_ble") is Status.OK
            assert dongle.status().active_view == dongle_pb2.VIEW_HUNT_BLE
            time.sleep(0.3)
            dongle.scan_ble()
            time.sleep(0.3)
            est_b = dongle.distance_estimate()
            assert est_b.valid and est_b.is_ble
            assert est_b.target_addr.upper() in (b1.upper(), b2.upper())

        # 4. >32-byte comma-separated multi-target string via SetDistanceConfig RPC
        long_target = f"{t1},{t2}"
        assert len(long_target) > 32
        assert dongle.set_view("distance") is Status.OK
        assert (
            dongle.set_distance_config(target_kind="wifi", target=long_target, env="open")
            is Status.OK
        )
        est_rpc = dongle.distance_estimate()
        assert est_rpc.valid and est_rpc.target_addr.upper() in (t1.upper(), t2.upper())
    finally:
        for fname, orig in saved.items():
            if orig is None:
                dongle.sd_delete(fname)
            else:
                off = 0
                while off < len(orig) or off == 0:
                    chunk = orig[off : off + 256]
                    dongle.storage.WriteFileChunk(path=fname, offset=off, data=chunk)
                    off += len(chunk)
                    if len(chunk) < 256:
                        break
                    if off == len(orig):
                        dongle.storage.WriteFileChunk(path=fname, offset=off, data=b"")
                        break
        dongle.set_distance_config(target_kind="auto", target="", env="indoor")
        dongle.set_view("pet")


def test_switch_to_zephyr_shell_via_rpc_and_back_via_command(
    request: pytest.FixtureRequest, dongle: DongleClient
) -> None:
    port = dongle.port
    baud = request.config.getoption("--baud")

    # 1. Switch from Pigweed RPC -> native Zephyr shell via RPC.
    assert dongle.set_console_mode(zephyr_shell=True) is Status.OK
    dongle.close()
    time.sleep(0.15)

    try:
        # 2. Interact directly with the native Zephyr shell over raw serial,
        #    then type `rpc` to switch back to Pigweed HDLC RPC mode.
        with serial.Serial(port, baudrate=baud, timeout=0.1, dsrdtr=False, rtscts=False) as ser:
            ser.reset_input_buffer()
            ser.write(b"wifi status\r\n")
            out = _read_until(ser, b"uart:~$")
            assert b"Status:" in out, f"Unexpected shell output: {out!r}"

            ser.write(b"rpc\r\n")
            back = _read_until(ser, b"Pigweed HDLC RPC")
            assert b"Pigweed HDLC RPC" in back, f"Missing RPC switch banner: {back!r}"
    finally:
        # 3. Reopen the module-scoped fixture so subsequent tests keep working.
        time.sleep(0.1)
        dongle.reopen()

    assert dongle.status().uptime_ms > 0


def test_switch_via_escape_sequences(
    request: pytest.FixtureRequest, dongle: DongleClient
) -> None:
    port = dongle.port
    baud = request.config.getoption("--baud")

    dongle.close()
    time.sleep(0.1)

    try:
        # 1. From Pigweed RPC mode, send Ctrl+] x3 (\x1d\x1d\x1d) to enter Zephyr shell.
        with serial.Serial(port, baudrate=baud, timeout=0.1, dsrdtr=False, rtscts=False) as ser:
            ser.reset_input_buffer()
            ser.write(b"\x1d\x1d\x1d")
            banner = _read_until(ser, b"uart:~$")
            assert b"Zephyr shell" in banner, f"Missing shell banner: {banner!r}"

            ser.write(b"net iface\r\n")
            out = _read_until(ser, b"wlan0")
            assert b"wlan0" in out, f"Expected wlan0 from native shell: {out!r}"

            # 2. Send a single Ctrl+] (\x1d) to escape back to Pigweed HDLC RPC mode.
            ser.write(b"\x1d")
            back = _read_until(ser, b"Pigweed HDLC RPC")
            assert b"Pigweed HDLC RPC" in back, f"Missing RPC return banner: {back!r}"
    finally:
        # 3. Reopen the module-scoped fixture and verify Pigweed RPC works immediately.
        time.sleep(0.1)
        dongle.reopen()

    assert dongle.status().uptime_ms > 0


def test_rpc_latency_and_sd_streaming_benchmark(
    dongle: DongleClient, tmp_path
) -> None:
    """Benchmarks unary RPC latency and streaming microSD upload/readback."""
    # 1. Unary RPC round-trip latency (guards against serial read stalls).
    iters = 20
    t0 = time.monotonic()
    for _ in range(iters):
        assert dongle.status().uptime_ms > 0
    avg_ms = ((time.monotonic() - t0) / iters) * 1000.0
    assert avg_ms < 10.0, f"RPC latency too high: {avg_ms:.2f} ms/RPC (expected < 10 ms)"

    info = dongle.sd_info()
    if not info.mounted:
        pytest.skip("microSD card not mounted; skipping SD streaming benchmark")

    # 2. Bidirectional streaming upload benchmark (64 KB binary payload).
    payload_size = 64 * 1024
    # Deterministic high-entropy pattern (includes HDLC escape bytes 0x7E/0x7D).
    payload = bytes(((i * 131 + (i >> 8) * 17) & 0xFF) for i in range(payload_size))
    local_file = tmp_path / "bench_64k.bin"
    local_file.write_bytes(payload)
    remote_path = "apps/_bench_64k.bin"

    try:
        t_up = time.monotonic()
        written = dongle.sd_write(local_file, remote_path)
        dt_up = time.monotonic() - t_up
        assert written == payload_size
        up_kbs = (payload_size / 1024.0) / max(dt_up, 1e-6)
        assert up_kbs >= 50.0, (
            f"Streaming SD upload too slow: {up_kbs:.1f} KB/s (expected >= 50 KB/s)"
        )

        # 3. Readback integrity + download throughput check.
        t_dn = time.monotonic()
        status, readback = dongle.sd_read(remote_path, timeout_s=15.0)
        dt_dn = time.monotonic() - t_dn
        assert status is Status.OK
        assert readback == payload, "SD readback mismatch after streaming upload"
        dn_kbs = (payload_size / 1024.0) / max(dt_dn, 1e-6)
        print(
            f"\n[benchmark] RPC={avg_ms:.2f} ms/call | "
            f"SD upload={up_kbs:.1f} KB/s ({dt_up:.2f}s) | "
            f"SD download={dn_kbs:.1f} KB/s ({dt_dn:.2f}s)"
        )
    finally:
        try:
            dongle.sd_delete(remote_path)
        except Exception:
            pass


def test_reboot_to_bootloader(request: pytest.FixtureRequest) -> None:
    if not request.config.getoption("--run-bootrom"):
        pytest.skip("Pass --run-bootrom to test RebootToBootloader on hardware")

    explicit_port = request.config.getoption("--port")
    baud = request.config.getoption("--baud")

    with DongleClient(port=explicit_port, baudrate=baud) as client:
        assert client.reboot_to_bootloader() is Status.OK

    # Wait for the 150ms delayed work + ESP32-S3 reset into ROM download mode.
    time.sleep(1.0)
    boot_port = wait_for_port(explicit_port, timeout_s=8.0)

    # 1. Confirm the chip is in ROM download mode WITHOUT RTS/DTR reset and
    #    that RTC_CNTL_FORCE_DOWNLOAD_BOOT (0x6000812C bit 0) is set.
    read_proc = subprocess.run(
        [
            sys.executable,
            "-m",
            "esptool",
            "--chip",
            "esp32s3",
            "--port",
            boot_port,
            "--before",
            "no-reset",
            "--after",
            "no-reset",
            "read-mem",
            "0x6000812C",
        ],
        capture_output=True,
        text=True,
        timeout=15,
    )
    assert read_proc.returncode == 0, f"esptool failed:\n{read_proc.stdout}\n{read_proc.stderr}"
    assert "ESP32-S3" in read_proc.stdout
    assert "0x6000812c = 0x00000001" in read_proc.stdout.lower()

    # 2. Clear RTC_CNTL_FORCE_DOWNLOAD_BOOT and watchdog-reset back to firmware.
    reset_proc = subprocess.run(
        [
            sys.executable,
            "-m",
            "esptool",
            "--chip",
            "esp32s3",
            "--port",
            boot_port,
            "--before",
            "no-reset",
            "--after",
            "watchdog-reset",
            "write-mem",
            "0x6000812C",
            "0",
            "1",
        ],
        capture_output=True,
        text=True,
        timeout=15,
    )
    assert reset_proc.returncode == 0, f"reset failed:\n{reset_proc.stdout}\n{reset_proc.stderr}"

    # 3. Wait for USB re-enumeration and confirm Pigweed RPC is back up.
    time.sleep(1.5)
    app_port = wait_for_port(explicit_port, timeout_s=8.0)
    time.sleep(0.5)
    with DongleClient(port=app_port, baudrate=baud) as client:
        assert client.status().uptime_ms > 0
