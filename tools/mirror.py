#!/usr/bin/env python3
"""Live LCD mirror for the LilyGO T-Dongle S3 over Pigweed HDLC RPC.

Supports four output modes:
  * Desktop GUI window (Tkinter, 4x crisp zoom + view buttons) — default when DISPLAY is set
  * Live ANSI truecolor terminal mirror (--ansi, or default when headless)
  * Live browser mirror (--web, http://127.0.0.1:8765)
  * One-shot PNG screenshot (--save path.png)
"""

from __future__ import annotations

import argparse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import io
import os
import select
import sys
import termios
import threading
import time
import tty

from PIL import Image

from dongle_client import DEFAULT_BAUD, DongleClient


def rgb_to_image(width: int, height: int, rgb: bytes, scale: int = 1) -> Image.Image:
    img = Image.frombytes("RGB", (width, height), rgb)
    if scale > 1:
        img = img.resize((width * scale, height * scale), Image.Resampling.NEAREST)
    return img


def render_ansi_frame(
    width: int, height: int, rgb: bytes, compact: bool = False
) -> str:
    """Renders RGB888 pixels as 24-bit ANSI Unicode half-blocks (▀)."""
    step_x = 2 if compact else 1
    step_y = 4 if compact else 2
    lines: list[str] = []
    for y in range(0, height, step_y):
        y2 = min(y + (step_y // 2), height - 1)
        row_parts: list[str] = []
        last_fg = None
        last_bg = None
        for x in range(0, width, step_x):
            i1 = (y * width + x) * 3
            i2 = (y2 * width + x) * 3
            fg = (rgb[i1], rgb[i1 + 1], rgb[i1 + 2])
            bg = (rgb[i2], rgb[i2 + 1], rgb[i2 + 2])
            if fg != last_fg or bg != last_bg:
                row_parts.append(
                    f"\x1b[38;2;{fg[0]};{fg[1]};{fg[2]};48;2;{bg[0]};{bg[1]};{bg[2]}m"
                )
                last_fg, last_bg = fg, bg
            row_parts.append("▀")
        row_parts.append("\x1b[0m")
        lines.append("".join(row_parts))
    return "\n".join(lines)


def run_ansi_mirror(
    client: DongleClient, interval_s: float, compact: bool, scale: int
) -> int:
    fd_in = sys.stdin.fileno()
    is_tty = sys.stdin.isatty()
    old_tty = termios.tcgetattr(fd_in) if is_tty else None
    shot_num = 1
    status_note = ""
    try:
        if is_tty:
            tty.setcbreak(fd_in)
        sys.stdout.write("\x1b[2J\x1b[?25l")
        sys.stdout.flush()
        while True:
            t0 = time.monotonic()
            w, h, rgb = client.capture_screen()
            dt_ms = (time.monotonic() - t0) * 1000.0
            frame = render_ansi_frame(w, h, rgb, compact=compact)
            hdr = (
                f"T-Dongle S3 LCD Mirror ({w}x{h}, {dt_ms:.0f} ms)  "
                f"[0:Pet 1:Over 2:Ch 3:APs 4:Link 5:BLE 6:WF 7:Dist k:Kitten d:Puppy b:Boop r:Scan s:PNG q:Quit]"
            )
            if status_note:
                hdr += f"  | {status_note}"
            sys.stdout.write(f"\x1b[H{hdr}\x1b[K\n{frame}\n")
            sys.stdout.flush()

            wait_until = time.monotonic() + interval_s
            while True:
                rem = wait_until - time.monotonic()
                if rem <= 0:
                    break
                if not is_tty:
                    time.sleep(rem)
                    break
                rlist, _, _ = select.select([fd_in], [], [], rem)
                if not rlist:
                    break
                ch = os.read(fd_in, 1).decode(errors="ignore").lower()
                if ch == "q":
                    return 0
                if ch == "0":
                    client.set_view("pet")
                    status_note = "View: pet"
                    break
                if ch == "1":
                    client.set_view("overview")
                    status_note = "View: overview"
                    break
                if ch == "2":
                    client.set_view("channels")
                    status_note = "View: channels"
                    break
                if ch == "3":
                    client.set_view("aps")
                    status_note = "View: aps"
                    break
                if ch == "4":
                    client.set_view("link")
                    status_note = "View: link"
                    break
                if ch == "5":
                    client.set_view("ble")
                    status_note = "View: ble"
                    break
                if ch == "6":
                    client.set_view("waterfall")
                    status_note = "View: waterfall"
                    break
                if ch == "7":
                    client.set_view("distance")
                    status_note = "View: distance"
                    break
                if ch == "k":
                    client.set_pet("kitten", boop=True)
                    client.set_view("pet")
                    status_note = "Pet: Mochi (kitten)"
                    break
                if ch == "d":
                    client.set_pet("puppy", boop=True)
                    client.set_view("pet")
                    status_note = "Pet: Biscuit (puppy)"
                    break
                if ch == "b":
                    client.boop_pet()
                    status_note = "Boop! <3"
                    break
                if ch == "r":
                    status_note = "Scanning RF..."
                    client.scan_wifi()
                    status_note = "RF scan done"
                    break
                if ch == "s":
                    out_path = f"tdongle_screen_{shot_num}.png"
                    shot_num += 1
                    rgb_to_image(w, h, rgb, scale=scale).save(out_path)
                    status_note = f"Saved {out_path}"
                    break
    except KeyboardInterrupt:
        return 0
    finally:
        sys.stdout.write("\x1b[0m\x1b[?25h\n")
        sys.stdout.flush()
        if old_tty is not None:
            termios.tcsetattr(fd_in, termios.TCSADRAIN, old_tty)


def run_gui_mirror(client: DongleClient, interval_s: float, scale: int) -> int:
    import tkinter as tk
    from PIL import ImageTk

    root = tk.Tk()
    root.title("T-Dongle S3 LCD Mirror")
    root.configure(bg="#11161d")

    img_label = tk.Label(root, bg="#000000", bd=4, relief="sunken")
    img_label.pack(padx=12, pady=(12, 6))

    info_var = tk.StringVar(value="Connecting...")
    tk.Label(
        root, textvariable=info_var, fg="#cbd5e1", bg="#11161d", font=("monospace", 10)
    ).pack(pady=(0, 6))

    lock = threading.Lock()
    latest_img: dict[str, Image.Image | None] = {"img": None}
    shot_counter = [1]

    def set_view(name: str) -> None:
        def _worker():
            with lock:
                client.set_view(name)
        threading.Thread(target=_worker, daemon=True).start()

    def trigger_scan() -> None:
        info_var.set("Scanning 2.4 GHz RF...")
        def _worker():
            with lock:
                aps = client.scan_wifi()
            root.after(0, lambda: info_var.set(f"Scan complete ({len(aps)} APs)"))
        threading.Thread(target=_worker, daemon=True).start()

    def save_png() -> None:
        im = latest_img["img"]
        if im is not None:
            path = f"tdongle_screen_{shot_counter[0]}.png"
            shot_counter[0] += 1
            im.save(path)
            info_var.set(f"Saved {path}")

    btn_frame = tk.Frame(root, bg="#11161d")
    btn_frame.pack(pady=(0, 12))
    for label, cmd in [
        ("Pet", lambda: set_view("pet")),
        ("Kitten", lambda: threading.Thread(target=lambda: (lock.acquire(), client.set_pet("kitten", boop=True), client.set_view("pet"), lock.release()), daemon=True).start()),
        ("Puppy", lambda: threading.Thread(target=lambda: (lock.acquire(), client.set_pet("puppy", boop=True), client.set_view("pet"), lock.release()), daemon=True).start()),
        ("Overview", lambda: set_view("overview")),
        ("Channels", lambda: set_view("channels")),
        ("Waterfall", lambda: set_view("waterfall")),
        ("APs", lambda: set_view("aps")),
        ("Link", lambda: set_view("link")),
        ("Distance", lambda: set_view("distance")),
        ("BLE", lambda: set_view("ble")),
        ("Scan RF", trigger_scan),
        ("Save PNG", save_png),
    ]:
        tk.Button(
            btn_frame,
            text=label,
            command=cmd,
            bg="#1e293b",
            fg="#f8fafc",
            activebackground="#334155",
            activeforeground="#ffffff",
            relief="flat",
            padx=10,
            pady=4,
        ).pack(side=tk.LEFT, padx=4)

    photo_ref: list[ImageTk.PhotoImage | None] = [None]
    stopped = threading.Event()

    def poll_loop() -> None:
        while not stopped.is_set():
            t0 = time.monotonic()
            try:
                with lock:
                    w, h, rgb = client.capture_screen()
                dt_ms = (time.monotonic() - t0) * 1000.0
                im = rgb_to_image(w, h, rgb, scale=scale)
                latest_img["img"] = im

                def _update(image=im, ms=dt_ms, width=w, height=h):
                    ph = ImageTk.PhotoImage(image)
                    photo_ref[0] = ph
                    img_label.configure(image=ph)
                    info_var.set(f"{width}x{height} @ {scale}x  ({ms:.0f} ms/frame)")

                root.after(0, _update)
            except Exception as exc:
                root.after(0, lambda e=exc: info_var.set(f"Error: {e}"))
            stopped.wait(interval_s)

    thread = threading.Thread(target=poll_loop, daemon=True)
    thread.start()

    def on_close() -> None:
        stopped.set()
        root.destroy()

    root.protocol("WM_DELETE_WINDOW", on_close)
    root.mainloop()
    stopped.set()
    return 0


WEB_HTML = """<!doctype html>
<html>
<head>
<meta charset="utf-8">
<title>T-Dongle S3 LCD Mirror</title>
<style>
  body { background:#0f172a; color:#e2e8f0; font-family:system-ui,monospace;
         display:flex; flex-direction:column; align-items:center; padding:24px; }
  .bezel { background:#1e293b; padding:18px 24px; border-radius:16px;
           box-shadow:0 12px 32px rgba(0,0,0,.5); border:2px solid #334155; }
  img { image-rendering:pixelated; width:640px; height:320px; display:block;
        background:#000; border:2px solid #020617; }
  .bar { margin-top:14px; display:flex; gap:8px; justify-content:center; flex-wrap:wrap; }
  button { background:#334155; color:#f8fafc; border:none; border-radius:6px;
           padding:8px 14px; cursor:pointer; font-family:inherit; }
  button:hover { background:#475569; }
  #meta { margin-top:10px; font-size:13px; color:#94a3b8; text-align:center; }
</style>
</head>
<body>
  <div class="bezel">
    <img id="lcd" src="/frame.png" alt="T-Dongle S3 LCD"/>
    <div class="bar">
      <button onclick="act('/view/pet')">Pet</button>
      <button onclick="act('/pet/kitten')">Kitten</button>
      <button onclick="act('/pet/puppy')">Puppy</button>
      <button onclick="act('/view/overview')">Overview</button>
      <button onclick="act('/view/channels')">Channels</button>
      <button onclick="act('/view/waterfall')">Waterfall</button>
      <button onclick="act('/view/aps')">APs</button>
      <button onclick="act('/view/link')">Link</button>
      <button onclick="act('/view/distance')">Distance</button>
      <button onclick="act('/view/ble')">BLE</button>
      <button onclick="act('/scan')">Scan RF</button>
      <a href="/frame.png" download="tdongle_screen.png"><button>Download PNG</button></a>
    </div>
    <div id="meta">Streaming live from T-Dongle S3...</div>
  </div>
<script>
  const img = document.getElementById('lcd');
  const meta = document.getElementById('meta');
  async function refresh() {
    const t0 = performance.now();
    try {
      const r = await fetch('/frame.png?t=' + Date.now());
      if (r.ok) {
        const blob = await r.blob();
        const url = URL.createObjectURL(blob);
        const old = img.dataset.url;
        img.src = url;
        img.dataset.url = url;
        if (old) URL.revokeObjectURL(old);
        meta.textContent = 'Live 160x80 RGB565 (' + Math.round(performance.now() - t0) + ' ms)';
      }
    } catch (e) { meta.textContent = 'Disconnected: ' + e; }
    setTimeout(refresh, 350);
  }
  async function act(path) {
    meta.textContent = 'Sending ' + path + '...';
    await fetch(path, {method:'POST'});
  }
  refresh();
</script>
</body>
</html>
"""


def run_web_mirror(client: DongleClient, host: str, http_port: int, scale: int) -> int:
    lock = threading.Lock()

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, fmt, *args):
            return

        def do_GET(self):
            if self.path == "/" or self.path.startswith("/?"):
                body = WEB_HTML.encode()
                self.send_response(200)
                self.send_header("Content-Type", "text/html; charset=utf-8")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)
                return
            if self.path.startswith("/frame.png"):
                with lock:
                    w, h, rgb = client.capture_screen()
                buf = io.BytesIO()
                rgb_to_image(w, h, rgb, scale=scale).save(buf, format="PNG")
                data = buf.getvalue()
                self.send_response(200)
                self.send_header("Content-Type", "image/png")
                self.send_header("Cache-Control", "no-store")
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)
                return
            self.send_error(404)

        def do_POST(self):
            if self.path.startswith("/view/"):
                view = self.path.split("/view/", 1)[1]
                with lock:
                    client.set_view(view)
                self.send_response(204)
                self.end_headers()
                return
            if self.path.startswith("/pet/"):
                species = self.path.split("/pet/", 1)[1]
                with lock:
                    client.set_pet(species, boop=True)
                    client.set_view("pet")
                self.send_response(204)
                self.end_headers()
                return
            if self.path == "/scan":
                with lock:
                    client.scan_wifi()
                self.send_response(204)
                self.end_headers()
                return
            self.send_error(404)

    server = ThreadingHTTPServer((host, http_port), Handler)
    print(f"T-Dongle S3 Web Mirror running at http://{host}:{http_port}  (Ctrl+C to quit)")
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        server.server_close()
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Mirror the T-Dongle S3 160x80 ST7735R LCD over Pigweed RPC."
    )
    parser.add_argument("-p", "--port", default=None, help="Serial port (auto-detected by default)")
    parser.add_argument("-b", "--baud", type=int, default=DEFAULT_BAUD)
    parser.add_argument("--scale", type=int, default=4, help="Pixel scale factor for GUI/PNG/web (default: 4)")
    parser.add_argument("--interval", type=float, default=0.35, help="Refresh interval in seconds (default: 0.35)")
    parser.add_argument(
        "--view",
        choices=["pet", "overview", "channels", "waterfall", "aps", "link", "distance", "ble"],
        help="Switch LCD view first",
    )
    parser.add_argument("--pet", choices=["kitten", "puppy"], help="Select pet species first")
    parser.add_argument("--boop", action="store_true", help="Boop the pet before capturing")
    parser.add_argument("--save", help="Capture a single PNG screenshot to this path and exit")
    parser.add_argument("--gui", action="store_true", help="Force desktop Tkinter GUI window")
    parser.add_argument("--ansi", action="store_true", help="Live 24-bit ANSI truecolor terminal mirror")
    parser.add_argument("--compact", action="store_true", help="Half-size ANSI output (80x20 chars)")
    parser.add_argument("--web", action="store_true", help="Serve live browser mirror over HTTP")
    parser.add_argument("--http-host", default="127.0.0.1", help="HTTP bind host for --web")
    parser.add_argument("--http-port", type=int, default=8765, help="HTTP port for --web (default: 8765)")
    args = parser.parse_args()

    with DongleClient(port=args.port, baudrate=args.baud) as client:
        if args.pet:
            client.set_pet(args.pet, boop=args.boop)
        elif args.boop:
            client.boop_pet()
        if args.view:
            client.set_view(args.view)
        if args.view or args.pet or args.boop:
            time.sleep(0.2)

        if args.save:
            w, h, rgb = client.capture_screen()
            rgb_to_image(w, h, rgb, scale=args.scale).save(args.save)
            print(f"Saved {w}x{h} (scaled {args.scale}x -> {w * args.scale}x{h * args.scale}) to {args.save}")
            return 0

        if args.web:
            return run_web_mirror(client, args.http_host, args.http_port, args.scale)

        has_display = bool(os.environ.get("DISPLAY") or os.environ.get("WAYLAND_DISPLAY"))
        if args.gui or (not args.ansi and has_display):
            return run_gui_mirror(client, args.interval, args.scale)

        return run_ansi_mirror(client, args.interval, args.compact, args.scale)


if __name__ == "__main__":
    raise SystemExit(main())
