"""Host-side Pigweed HDLC + RPC client for the LilyGO T-Dongle S3."""

from __future__ import annotations

import glob
import logging
import os
import pathlib
import subprocess
import sys
import threading
import time
from typing import Callable

import serial

APP_DIR = pathlib.Path(__file__).resolve().parents[1]
WORKSPACE_ROOT = APP_DIR.parent
PIGWEED_DIR = WORKSPACE_ROOT / "modules" / "lib" / "pigweed"
BUILD_PY_PROTOS = WORKSPACE_ROOT / "build" / "pw_python_protos" / "python"
PROTO_FILE = APP_DIR / "proto" / "dongle.proto"

DEVICE_LOG = logging.getLogger("tdongle.device")


def setup_pigweed_path() -> pathlib.Path:
    """Adds Pigweed Python modules and generated protos to sys.path."""
    # Ensure build/pw_python_protos/python exists and has packet_pb2 + dongle_pb2.
    BUILD_PY_PROTOS.mkdir(parents=True, exist_ok=True)
    packet_pb2 = BUILD_PY_PROTOS / "pw_rpc" / "internal" / "packet_pb2.py"
    dongle_pb2 = BUILD_PY_PROTOS / "tdongle" / "dongle_pb2.py"

    protoc_candidate = pathlib.Path(sys.executable).resolve().parent / "protoc"
    protoc_bin = str(protoc_candidate) if protoc_candidate.is_file() else "protoc"

    if not packet_pb2.exists():
        subprocess.run(
            [
                protoc_bin,
                f"-I{PIGWEED_DIR}",
                f"--python_out={BUILD_PY_PROTOS}",
                str(PIGWEED_DIR / "pw_rpc" / "internal" / "packet.proto"),
            ],
            check=True,
        )

    if not dongle_pb2.exists() or (
        PROTO_FILE.stat().st_mtime > dongle_pb2.stat().st_mtime
    ):
        (BUILD_PY_PROTOS / "tdongle").mkdir(parents=True, exist_ok=True)
        subprocess.run(
            [
                protoc_bin,
                f"-I{APP_DIR / 'proto'}",
                f"--python_out={BUILD_PY_PROTOS / 'tdongle'}",
                str(PROTO_FILE),
            ],
            check=True,
        )

    if str(BUILD_PY_PROTOS) not in sys.path:
        sys.path.insert(0, str(BUILD_PY_PROTOS))

    for py_dir in sorted(PIGWEED_DIR.glob("pw_*/py")):
        path_str = str(py_dir)
        if path_str not in sys.path:
            sys.path.append(path_str)

    return BUILD_PY_PROTOS


setup_pigweed_path()

import pw_hdlc.rpc  # noqa: E402
from pw_status import Status  # noqa: E402
from pw_stream import stream_readers  # noqa: E402
from tdongle import dongle_pb2  # noqa: E402


DEFAULT_BAUD = int(os.environ.get("TDONGLE_BAUD", "115200"))


def detect_port(explicit: str | None = None) -> str:
    """Returns explicit port, TDONGLE_PORT, or auto-detected T-Dongle port."""
    if explicit:
        return explicit
    env_port = os.environ.get("TDONGLE_PORT")
    if env_port:
        return env_port
    for pattern in (
        "/dev/serial/by-id/usb-Espressif_USB_JTAG*",
        "/dev/serial/by-id/usb-LilyGO_T-Dongle*",
    ):
        matches = sorted(glob.glob(pattern))
        if matches:
            return os.path.realpath(matches[0])
    return "/dev/ttyACM1"


def wait_for_port(explicit: str | None = None, timeout_s: float = 10.0) -> str:
    """Waits until the T-Dongle serial device is present and accessible."""
    deadline = time.time() + timeout_s
    while time.time() < deadline:
        port = detect_port(explicit)
        if os.path.exists(port) and os.access(port, os.R_OK | os.W_OK):
            return port
        time.sleep(0.1)
    raise TimeoutError(f"Timed out waiting for T-Dongle serial port ({explicit or 'auto'})")


class DongleClient:
    """Connects to the T-Dongle S3 over HDLC (RPC on 'R', logs on address 1)."""

    def __init__(
        self,
        port: str | None = None,
        baudrate: int = DEFAULT_BAUD,
        log_callback: Callable[[str], None] | None = None,
    ) -> None:
        self.port = detect_port(port)
        self.baudrate = baudrate
        self._log_callback = log_callback
        self._logs_lock = threading.Lock()
        self.recent_logs: list[str] = []
        self._closed = True
        self._open_serial()

    def _open_serial(self) -> None:
        self._serial = serial.Serial(
            self.port,
            baudrate=self.baudrate,
            timeout=0,
            write_timeout=2.0,
            dsrdtr=False,
            rtscts=False,
        )
        self._serial.reset_input_buffer()

        # SelectableReader blocks in select() until bytes arrive, then
        # timeout=0 reads whatever is ready immediately (eliminates the
        # 100 ms per-packet stall from pyserial.read(4096) with timeout=0.1).
        self._reader = stream_readers.SelectableReader(self._serial, 4096)
        self._hdlc = pw_hdlc.rpc.HdlcRpcClient(
            self._reader,
            [dongle_pb2],
            pw_hdlc.rpc.default_channels(self._serial.write),
            output=self._handle_log,
            rpc_frames_address=pw_hdlc.rpc.DEFAULT_ADDRESS,
            log_frames_address=pw_hdlc.rpc.STDOUT_ADDRESS,
        )
        self._closed = False

    def reopen(self) -> None:
        """Reopens a previously closed client on the same serial port."""
        if not getattr(self, "_closed", False):
            self.close()
        self._open_serial()

    def _handle_log(self, data: bytes) -> None:
        text = data.decode("utf-8", errors="replace").rstrip("\r\n")
        if not text:
            return
        with self._logs_lock:
            self.recent_logs.append(text)
            if len(self.recent_logs) > 500:
                del self.recent_logs[: len(self.recent_logs) - 500]
        DEVICE_LOG.info("%s", text)
        if self._log_callback is not None:
            self._log_callback(text)

    @property
    def rpcs(self):
        return self._hdlc.rpcs()

    @property
    def dongle(self):
        return self._hdlc.rpcs().tdongle.Dongle

    @property
    def radio(self):
        return self._hdlc.rpcs().tdongle.Radio

    @property
    def storage(self):
        return self._hdlc.rpcs().tdongle.Storage

    def get_logs(self) -> list[str]:
        with self._logs_lock:
            return list(self.recent_logs)

    def clear_logs(self) -> None:
        with self._logs_lock:
            self.recent_logs.clear()

    # Convenience wrappers around tdongle.Dongle RPCs.
    def status(self, timeout_s: float = 3.0):
        res = self.dongle.GetStatus(pw_rpc_timeout_s=timeout_s)
        if res.status is not Status.OK:
            raise RuntimeError(f"GetStatus failed: {res.status}")
        return res.response

    def set_led(
        self,
        r: int,
        g: int,
        b: int,
        override_enabled: bool = True,
        timeout_s: float = 3.0,
    ) -> Status:
        res = self.dongle.SetLed(
            override_enabled=override_enabled,
            r=r,
            g=g,
            b=b,
            pw_rpc_timeout_s=timeout_s,
        )
        return res.status

    def led_rainbow(self, timeout_s: float = 3.0) -> Status:
        return self.set_led(0, 0, 0, override_enabled=False, timeout_s=timeout_s)

    def display_message(self, text: str, timeout_s: float = 3.0) -> Status:
        res = self.dongle.DisplayMessage(text=text, pw_rpc_timeout_s=timeout_s)
        return res.status

    def set_view(self, view: str | int, timeout_s: float = 3.0) -> Status:
        view_map = {
            "overview": dongle_pb2.VIEW_OVERVIEW,
            "channels": dongle_pb2.VIEW_CHANNELS,
            "waterfall": dongle_pb2.VIEW_WATERFALL,
            "wf": dongle_pb2.VIEW_WATERFALL,
            "aps": dongle_pb2.VIEW_APS,
            "link": dongle_pb2.VIEW_LINK,
            "distance": dongle_pb2.VIEW_DISTANCE,
            "dist": dongle_pb2.VIEW_DISTANCE,
            "radar": dongle_pb2.VIEW_DISTANCE,
            "pet": dongle_pb2.VIEW_PET,
            "ble": dongle_pb2.VIEW_BLE,
            "hunt_wifi": dongle_pb2.VIEW_HUNT_WIFI,
            "hunt-wifi": dongle_pb2.VIEW_HUNT_WIFI,
            "hunt_ble": dongle_pb2.VIEW_HUNT_BLE,
            "hunt-ble": dongle_pb2.VIEW_HUNT_BLE,
        }
        enum_val = view_map[view.lower()] if isinstance(view, str) else int(view)
        res = self.dongle.SetView(view=enum_val, pw_rpc_timeout_s=timeout_s)
        return res.status

    def set_pet(
        self, species: str | int = "kitten", boop: bool = False, timeout_s: float = 3.0
    ) -> Status:
        species_map = {
            "kitten": dongle_pb2.PET_KITTEN,
            "cat": dongle_pb2.PET_KITTEN,
            "mochi": dongle_pb2.PET_KITTEN,
            "puppy": dongle_pb2.PET_PUPPY,
            "dog": dongle_pb2.PET_PUPPY,
            "biscuit": dongle_pb2.PET_PUPPY,
        }
        enum_val = (
            species_map[species.lower()] if isinstance(species, str) else int(species)
        )
        res = self.dongle.SetPet(
            species=enum_val, boop=boop, pw_rpc_timeout_s=timeout_s
        )
        return res.status

    def boop_pet(self, timeout_s: float = 3.0) -> Status:
        cur = self.status(timeout_s=timeout_s).pet_species
        return self.set_pet(cur, boop=True, timeout_s=timeout_s)

    def scan_wifi(self, timeout_s: float = 12.0) -> list:
        res = self.radio.ScanWifi(pw_rpc_timeout_s=timeout_s)
        if res.status is not Status.OK:
            raise RuntimeError(f"ScanWifi failed: {res.status}")
        return list(res.responses)

    def channel_report(self, timeout_s: float = 12.0):
        res = self.radio.GetChannelReport(pw_rpc_timeout_s=timeout_s)
        if res.status is not Status.OK:
            raise RuntimeError(f"GetChannelReport failed: {res.status}")
        return res.response

    def link_quality(self, timeout_s: float = 5.0):
        res = self.radio.GetLinkQuality(pw_rpc_timeout_s=timeout_s)
        if res.status is not Status.OK:
            raise RuntimeError(f"GetLinkQuality failed: {res.status}")
        return res.response

    def scan_lan(self, timeout_s: float = 20.0) -> tuple[Status, list]:
        res = self.radio.ScanLan(pw_rpc_timeout_s=timeout_s)
        return res.status, list(res.responses)

    def scan_ble(self, timeout_s: float = 12.0) -> list:
        res = self.radio.ScanBle(pw_rpc_timeout_s=timeout_s)
        if res.status is not Status.OK:
            raise RuntimeError(f"ScanBle failed: {res.status}")
        return list(res.responses)

    def capture_screen(self, timeout_s: float = 5.0) -> tuple[int, int, bytes]:
        """Captures the live 160x80 LCD framebuffer as (width, height, rgb888)."""
        res = self.dongle.CaptureScreen(pw_rpc_timeout_s=timeout_s)
        if res.status is not Status.OK:
            raise RuntimeError(f"CaptureScreen failed: {res.status}")
        chunks = list(res.responses)
        if not chunks:
            raise RuntimeError("CaptureScreen returned no rows")
        width = chunks[0].width
        height = chunks[0].height
        rgb = bytearray(width * height * 3)
        for chunk in chunks:
            raw = chunk.rgb565_be
            base_px = chunk.y_offset * width
            n_px = len(raw) // 2
            for i in range(n_px):
                px = (raw[2 * i] << 8) | raw[2 * i + 1]
                out_i = (base_px + i) * 3
                rgb[out_i] = ((px >> 11) & 0x1F) * 255 // 31
                rgb[out_i + 1] = ((px >> 5) & 0x3F) * 255 // 63
                rgb[out_i + 2] = (px & 0x1F) * 255 // 31
        return width, height, bytes(rgb)

    def set_distance_config(
        self,
        target_kind: str = "auto",
        target: str = "",
        env: str = "indoor",
        tx_power_1m_dbm: int = 0,
        timeout_s: float = 3.0,
    ) -> Status:
        kind_map = {
            "auto": dongle_pb2.DIST_TARGET_AUTO,
            "wifi": dongle_pb2.DIST_TARGET_WIFI,
            "ble": dongle_pb2.DIST_TARGET_BLE,
        }
        env_map = {
            "indoor": dongle_pb2.DIST_ENV_INDOOR,
            "open": dongle_pb2.DIST_ENV_OPEN,
            "dense": dongle_pb2.DIST_ENV_DENSE,
        }
        res = self.radio.SetDistanceConfig(
            target_kind=kind_map[target_kind.lower()],
            target=target,
            env=env_map[env.lower()],
            tx_power_1m_dbm=int(tx_power_1m_dbm),
            pw_rpc_timeout_s=timeout_s,
        )
        return res.status

    def distance_estimate(self, timeout_s: float = 3.0):
        res = self.radio.GetDistanceEstimate(pw_rpc_timeout_s=timeout_s)
        if res.status is not Status.OK:
            raise RuntimeError(f"GetDistanceEstimate failed: {res.status}")
        return res.response

    def exec_shell(self, command: str, timeout_s: float = 5.0):
        res = self.dongle.ExecShell(command=command, pw_rpc_timeout_s=timeout_s)
        if res.status is not Status.OK:
            raise RuntimeError(f"ExecShell failed: {res.status}")
        return res.response

    def set_console_mode(self, zephyr_shell: bool, timeout_s: float = 3.0) -> Status:
        mode = (
            dongle_pb2.CONSOLE_MODE_ZEPHYR_SHELL
            if zephyr_shell
            else dongle_pb2.CONSOLE_MODE_RPC
        )
        res = self.dongle.SetConsoleMode(mode=mode, pw_rpc_timeout_s=timeout_s)
        return res.status

    def reboot_to_bootloader(self, timeout_s: float = 3.0) -> Status:
        res = self.dongle.RebootToBootloader(pw_rpc_timeout_s=timeout_s)
        return res.status

    # Convenience wrappers around tdongle.Storage (microSD FAT32) RPCs.
    def sd_info(self, timeout_s: float = 5.0):
        res = self.storage.GetInfo(pw_rpc_timeout_s=timeout_s)
        if res.status is not Status.OK:
            raise RuntimeError(f"Storage.GetInfo failed: {res.status}")
        return res.response

    def sd_mount(self, timeout_s: float = 6.0):
        res = self.storage.Mount(pw_rpc_timeout_s=timeout_s)
        if res.status is not Status.OK:
            raise RuntimeError(f"Storage.Mount failed: {res.status}")
        return res.response

    def sd_unmount(self, timeout_s: float = 5.0):
        res = self.storage.Unmount(pw_rpc_timeout_s=timeout_s)
        if res.status is not Status.OK:
            raise RuntimeError(f"Storage.Unmount failed: {res.status}")
        return res.response

    def sd_set_logging(
        self, enabled: bool, interval_s: int = 0, timeout_s: float = 5.0
    ):
        res = self.storage.SetLogging(
            enabled=enabled, interval_s=int(interval_s), pw_rpc_timeout_s=timeout_s
        )
        if res.status is not Status.OK:
            raise RuntimeError(f"Storage.SetLogging failed: {res.status}")
        return res.response

    def sd_log_now(self, timeout_s: float = 5.0):
        res = self.storage.LogSnapshotNow(pw_rpc_timeout_s=timeout_s)
        if res.status is not Status.OK:
            raise RuntimeError(f"Storage.LogSnapshotNow failed: {res.status}")
        return res.response

    def sd_screenshot(self, timeout_s: float = 8.0):
        res = self.storage.SaveScreenshot(pw_rpc_timeout_s=timeout_s)
        if res.status is not Status.OK:
            raise RuntimeError(f"Storage.SaveScreenshot failed: {res.status}")
        return res.response

    def sd_save_config(self, timeout_s: float = 5.0):
        res = self.storage.SaveConfig(pw_rpc_timeout_s=timeout_s)
        if res.status is not Status.OK:
            raise RuntimeError(f"Storage.SaveConfig failed: {res.status}")
        return res.response

    def sd_load_config(self, timeout_s: float = 5.0):
        res = self.storage.LoadConfig(pw_rpc_timeout_s=timeout_s)
        if res.status is not Status.OK:
            raise RuntimeError(f"Storage.LoadConfig failed: {res.status}")
        return res.response

    def sd_list(self, path: str = "", timeout_s: float = 5.0) -> tuple[Status, list]:
        res = self.storage.ListFiles(path=path, pw_rpc_timeout_s=timeout_s)
        return res.status, list(res.responses)

    def sd_read(self, path: str, timeout_s: float = 15.0) -> tuple[Status, bytes]:
        res = self.storage.ReadFile(path=path, pw_rpc_timeout_s=timeout_s)
        if res.status is not Status.OK:
            return res.status, b""
        buf = bytearray()
        for chunk in res.responses:
            buf.extend(chunk.data)
        return res.status, bytes(buf)

    def sd_write(
        self,
        local_path: str | pathlib.Path,
        remote_path: str,
        chunk_size: int = 384,
        progress_cb: Callable[[int, int], None] | None = None,
        window_bytes: int = 1536,
    ) -> int:
        data = pathlib.Path(local_path).read_bytes()
        total = len(data)

        # Fast path: Pigweed bidirectional sliding-window streaming (Storage.UploadFile).
        if hasattr(self.storage, "UploadFile"):
            cond = threading.Condition()
            state: dict[str, object] = {
                "acked": 0,
                "window": window_bytes,
                "done": False,
                "status": None,
                "error": None,
            }

            def on_next(_call, ack) -> None:
                with cond:
                    if not ack.ok:
                        state["error"] = ack.message or "UploadFile failed"
                    else:
                        state["acked"] = max(int(state["acked"]), int(ack.bytes_written))
                        if ack.window_bytes > 0:
                            state["window"] = int(ack.window_bytes)
                    cond.notify_all()

            def on_completed(_call, status: Status) -> None:
                with cond:
                    state["status"] = status
                    state["done"] = True
                    cond.notify_all()

            def on_error(_call, status: Status) -> None:
                with cond:
                    state["status"] = status
                    state["error"] = f"RPC error: {status}"
                    state["done"] = True
                    cond.notify_all()

            call = self.storage.UploadFile.invoke(
                on_next=on_next, on_completed=on_completed, on_error=on_error
            )
            offset = 0
            fallback = False
            try:
                while True:
                    with cond:
                        while (
                            not state["done"]
                            and state["error"] is None
                            and (offset - int(state["acked"])) >= int(state["window"])
                        ):
                            if not cond.wait(timeout=10.0):
                                raise TimeoutError(
                                    f"UploadFile({remote_path}@{offset}) stalled waiting for ACK"
                                )
                        if state["status"] is Status.UNIMPLEMENTED:
                            fallback = True
                            break
                        if state["error"] is not None:
                            raise RuntimeError(
                                f"UploadFile({remote_path}@{offset}) failed: {state['error']}"
                            )
                        if state["done"]:
                            raise RuntimeError(
                                f"UploadFile({remote_path}@{offset}) closed early: {state['status']}"
                            )

                    chunk = data[offset : offset + chunk_size]
                    is_eof = (offset + len(chunk)) >= total
                    req_kwargs: dict[str, object] = {
                        "offset": offset,
                        "data": chunk,
                        "eof": is_eof,
                    }
                    if offset == 0:
                        req_kwargs["path"] = remote_path
                    call.send(**req_kwargs)
                    offset += len(chunk)
                    if progress_cb is not None:
                        progress_cb(offset, total)
                    if is_eof:
                        break

                if not fallback:
                    with cond:
                        while not state["done"]:
                            if not cond.wait(timeout=15.0):
                                raise TimeoutError(
                                    f"UploadFile({remote_path}) timed out waiting for final ACK"
                                )
                        if state["status"] is Status.UNIMPLEMENTED:
                            fallback = True
                        elif state["error"] is not None:
                            raise RuntimeError(
                                f"UploadFile({remote_path}) failed: {state['error']}"
                            )
                        elif state["status"] is not Status.OK:
                            raise RuntimeError(
                                f"UploadFile({remote_path}) failed: {state['status']}"
                            )
                    if not fallback:
                        return total
            except Exception:
                try:
                    call.cancel()
                except Exception:
                    pass
                if not fallback:
                    raise

        # Legacy fallback: unary WriteFileChunk (256 B chunks).
        legacy_chunk = min(chunk_size, 256)
        offset = 0
        while True:
            chunk = data[offset : offset + legacy_chunk]
            res = None
            for attempt in range(4):
                try:
                    res = self.storage.WriteFileChunk(
                        path=remote_path, offset=offset, data=chunk, pw_rpc_timeout_s=5.0
                    )
                    if res.status is Status.OK and res.response.ok:
                        break
                    if res.status is Status.OK and "(-5)" in res.response.message:
                        try:
                            self.sd_unmount()
                            time.sleep(0.1)
                            self.sd_mount()
                        except Exception:
                            pass
                except Exception:
                    if attempt == 3:
                        raise
                if attempt < 3:
                    time.sleep(0.15)
            if res is None or res.status is not Status.OK or not res.response.ok:
                msg = res.response.message if (res and res.status is Status.OK) else str(res.status if res else "timeout")
                raise RuntimeError(f"WriteFileChunk({remote_path}@{offset}) failed: {msg}")
            offset += len(chunk)
            if progress_cb is not None:
                progress_cb(offset, total)
            if len(chunk) < legacy_chunk:
                break
        return total

    def sd_delete(self, path: str, timeout_s: float = 5.0):
        res = self.storage.DeleteFile(path=path, pw_rpc_timeout_s=timeout_s)
        if res.status is not Status.OK:
            raise RuntimeError(f"Storage.DeleteFile failed: {res.status}")
        return res.response

    def sd_format(
        self, max_size_mb: int = 8192, confirm: bool = True, timeout_s: float = 45.0
    ):
        res = self.storage.FormatSd(
            max_size_mb=max_size_mb, confirm=confirm, pw_rpc_timeout_s=timeout_s
        )
        if res.status is not Status.OK:
            raise RuntimeError(f"Storage.FormatSd failed: {res.status}")
        return res.response

    def enter_usb_drive_mode(self, timeout_s: float = 5.0):
        res = self.storage.EnterUsbDriveMode(pw_rpc_timeout_s=timeout_s)
        if res.status is not Status.OK:
            raise RuntimeError(f"Storage.EnterUsbDriveMode failed: {res.status}")
        return res.response

    def exit_usb_drive_mode(self, timeout_s: float = 5.0):
        res = self.storage.ExitUsbDriveMode(pw_rpc_timeout_s=timeout_s)
        if res.status is not Status.OK:
            raise RuntimeError(f"Storage.ExitUsbDriveMode failed: {res.status}")
        return res.response

    # MCUboot A/B firmware updates (SD drop-in + Pigweed RPC streaming).
    def ota_info(self, timeout_s: float = 4.0):
        res = self.storage.GetOtaInfo(pw_rpc_timeout_s=timeout_s)
        if res.status is not Status.OK:
            raise RuntimeError(f"Storage.GetOtaInfo failed: {res.status}")
        return res.response

    def ota_apply_sd(self, path: str = "update.bin", timeout_s: float = 60.0):
        res = self.storage.ApplySdUpdate(path=path, pw_rpc_timeout_s=timeout_s)
        if res.status is not Status.OK:
            raise RuntimeError(f"Storage.ApplySdUpdate failed: {res.status}")
        return res.response

    def ota_stream_file(
        self,
        bin_path: str | pathlib.Path,
        reboot: bool = True,
        progress_cb: Callable[[int, int], None] | None = None,
        chunk_size: int = 384,
        window_bytes: int = 1536,
    ):
        data = pathlib.Path(bin_path).read_bytes()
        total = len(data)
        if total < 64 or data[:4] != b"\x3d\xb8\xf3\x96":
            raise ValueError(
                f"{bin_path} is not a signed MCUboot image (missing 0x96f3b83d header). "
                "Use build/app/zephyr/zephyr.signed.bin!"
            )
        begin = self.storage.OtaBegin(total_bytes=total, pw_rpc_timeout_s=5.0)
        if begin.status is not Status.OK or not begin.response.ok:
            msg = begin.response.message if begin.status is Status.OK else str(begin.status)
            raise RuntimeError(f"OtaBegin failed: {msg}")

        streamed = False
        try:
            if hasattr(self.storage, "OtaUpload"):
                cond = threading.Condition()
                state: dict[str, object] = {
                    "acked": 0,
                    "done": False,
                    "status": None,
                    "error": None,
                }

                def on_next(_call, resp) -> None:
                    with cond:
                        if not resp.ok:
                            state["error"] = resp.message or "OtaUpload failed"
                        else:
                            state["acked"] = max(int(state["acked"]), int(resp.bytes_written))
                        cond.notify_all()

                def on_completed(_call, status: Status) -> None:
                    with cond:
                        state["status"] = status
                        state["done"] = True
                        cond.notify_all()

                def on_error(_call, status: Status) -> None:
                    with cond:
                        state["status"] = status
                        state["error"] = f"RPC error: {status}"
                        state["done"] = True
                        cond.notify_all()

                call = self.storage.OtaUpload.invoke(
                    on_next=on_next, on_completed=on_completed, on_error=on_error
                )
                offset = 0
                fallback = False
                while offset < total:
                    with cond:
                        while (
                            not state["done"]
                            and state["error"] is None
                            and (offset - int(state["acked"])) >= window_bytes
                        ):
                            if not cond.wait(timeout=10.0):
                                raise TimeoutError(f"OtaUpload@{offset} stalled waiting for ACK")
                        if state["status"] is Status.UNIMPLEMENTED:
                            fallback = True
                            break
                        if state["error"] is not None:
                            raise RuntimeError(f"OtaUpload@{offset} failed: {state['error']}")
                        if state["done"]:
                            raise RuntimeError(f"OtaUpload@{offset} closed early: {state['status']}")
                    chunk = data[offset : offset + chunk_size]
                    call.send(offset=offset, data=chunk)
                    offset += len(chunk)
                    if progress_cb is not None:
                        progress_cb(offset, total)

                if not fallback:
                    with cond:
                        while not state["done"]:
                            if not cond.wait(timeout=15.0):
                                raise TimeoutError("OtaUpload timed out waiting for completion")
                        if state["status"] is Status.UNIMPLEMENTED:
                            fallback = True
                        elif state["error"] is not None:
                            raise RuntimeError(f"OtaUpload failed: {state['error']}")
                        elif state["status"] is not Status.OK:
                            raise RuntimeError(f"OtaUpload failed: {state['status']}")
                    if not fallback:
                        streamed = True

            if not streamed:
                legacy_chunk = min(chunk_size, 256)
                offset = 0
                while offset < total:
                    chunk = data[offset : offset + legacy_chunk]
                    w = self.storage.OtaWriteChunk(
                        offset=offset, data=chunk, pw_rpc_timeout_s=5.0
                    )
                    if w.status is not Status.OK or not w.response.ok:
                        msg = w.response.message if w.status is Status.OK else str(w.status)
                        raise RuntimeError(f"OtaWriteChunk@{offset} failed: {msg}")
                    offset += len(chunk)
                    if progress_cb is not None:
                        progress_cb(offset, total)
        except Exception:
            self.storage.OtaAbort(pw_rpc_timeout_s=2.0)
            raise
        fin = self.storage.OtaFinish(reboot=reboot, pw_rpc_timeout_s=8.0)
        if fin.status is not Status.OK or not fin.response.ok:
            msg = fin.response.message if fin.status is Status.OK else str(fin.status)
            raise RuntimeError(f"OtaFinish failed: {msg}")
        return fin.response

    def close(self) -> None:
        if getattr(self, "_closed", False):
            return
        self._closed = True
        try:
            self._hdlc.close()
        finally:
            if self._serial.is_open:
                self._serial.close()

    def __enter__(self) -> "DongleClient":
        return self

    def __exit__(self, *_exc) -> None:
        self.close()
