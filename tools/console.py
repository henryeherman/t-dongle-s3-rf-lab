#!/usr/bin/env python3
"""Interactive Pigweed console (and CLI) for the LilyGO T-Dongle S3."""

from __future__ import annotations

import argparse
from collections import defaultdict
import logging
import os
import select
import sys
import termios
import time
import tty

import serial

from dongle_client import DEFAULT_BAUD, DEVICE_LOG, DongleClient, detect_port
from pw_console.embed import PwConsoleEmbed
from pw_status import Status


WELCOME_MESSAGE = """
T-Dongle S3 Pigweed RPC Console (HDLC over USB-Serial/JTAG)

Device & Display helpers:
  status()                   -> GetStatus RPC (uptime, presses, IP, LED, view, pet)
  view("pet")                -> Switch LCD view: pet | overview | channels | aps | link
  pet("kitten"|"puppy")      -> Switch RF companion between Mochi (kitten) & Biscuit (puppy)
  boop()                     -> Give your RF companion a boop (<3)
  led(r, g, b) / led_mood()  -> Override APA102 LED or resume mood-synced glow
  msg("Hello!") / msg("")    -> Show or clear custom LCD message
  sh("wifi status")          -> Run a Zephyr shell command via ExecShell RPC
  shell_mode()               -> Switch USB port to native Zephyr shell
  bootrom()                  -> Reboot ESP32-S3 into USB ROM download mode

Read-only Wi-Fi, BLE & LAN diagnostic helpers:
  scan()                     -> Scan 2.4 GHz APs + RSSI bars + health insights
  channels()                 -> 2.4 GHz channel overlap analyzer & best channel
  ble()                      -> Passive BLE 5 advertisement scan + vendor decode
  link()                     -> Connected AP RSSI, PHY mode, IP & gateway RTT
  lan_scan()                 -> Polite /24 LAN device & MAC discovery (when connected)

Raw Pigweed RPCs:
  rpcs.tdongle.Dongle.*  |  rpcs.tdongle.Radio.*
""".strip()


def _rssi_bar(rssi: int, width: int = 8) -> str:
    clamped = max(-95, min(-35, rssi))
    filled = round((clamped + 95) * width / 60)
    return "█" * filled + "░" * (width - filled)


def _rssi_label(rssi: int) -> str:
    if rssi >= -55:
        return "Excellent"
    if rssi >= -67:
        return "Good"
    if rssi >= -75:
        return "Fair"
    if rssi >= -85:
        return "Weak"
    return "Very weak"


def format_wifi_scan(aps: list) -> str:
    lines = [
        f"Found {len(aps)} 2.4 GHz AP(s):",
        f"{'#':>2}  {'SSID':<24} {'BSSID':<17} {'Ch':>2}  {'RSSI':>4} {'Signal':<8} {'Security':<14} {'MFP'}",
        "-" * 88,
    ]
    non_std = []
    weak_sec = []
    by_ssid: dict[str, list] = defaultdict(list)
    hidden_count = 0

    for idx, ap in enumerate(aps, 1):
        name = "<hidden>" if ap.hidden or not ap.ssid else ap.ssid
        if ap.hidden or not ap.ssid:
            hidden_count += 1
        else:
            by_ssid[ap.ssid].append(ap)
        if ap.channel not in (1, 6, 11):
            non_std.append(ap)
        sec_upper = ap.security.upper()
        if "OPEN" in sec_upper or "NONE" in sec_upper or "WEP" in sec_upper or sec_upper == "WPA-PSK":
            weak_sec.append((name, ap.security))

        lines.append(
            f"{idx:>2}  {name[:24]:<24} {ap.bssid:<17} {ap.channel:>2}  "
            f"{ap.rssi:>4} {_rssi_bar(ap.rssi)} {ap.security[:14]:<14} {ap.mfp}"
        )

    lines.append("")
    lines.append("Diagnostics:")
    if non_std:
        chs = sorted({ap.channel for ap in non_std})
        lines.append(
            f"  * {len(non_std)} AP(s) on non-1/6/11 channels ({chs}): 20 MHz 2.4 GHz "
            "channels overlap neighbors by +/-2 channels, causing adjacent-channel interference."
        )
    else:
        lines.append("  * Clean channel plan: all visible APs use non-overlapping channels 1, 6, or 11.")

    multi = {s: v for s, v in by_ssid.items() if len(v) > 1}
    if multi:
        summary = ", ".join(
            f"{s} ({len(v)} APs on ch {sorted({a.channel for a in v})})"
            for s, v in list(multi.items())[:4]
        )
        lines.append(f"  * Multi-AP / mesh SSIDs detected: {summary}")

    # Group virtual BSSIDs sharing a single physical 2.4 GHz radio on the same channel.
    def _parse_mac(bssid: str) -> tuple[int, ...] | None:
        parts = bssid.split(":")
        if len(parts) != 6:
            return None
        try:
            return tuple(int(p, 16) for p in parts)
        except ValueError:
            return None

    def _same_radio(a_ch: int, a: tuple[int, ...], b_ch: int, b: tuple[int, ...]) -> bool:
        if a_ch != b_ch:
            return False
        if a[:5] == b[:5] and (a[5] & 0xF0) == (b[5] & 0xF0):
            return True
        if a[1:6] == b[1:6] and (a[0] & 0x01) == (b[0] & 0x01):
            return True
        if (a[0] & 0xFD) == (b[0] & 0xFD) and a[1:5] == b[1:5] and (a[5] & 0xF0) == (b[5] & 0xF0):
            return True
        return False

    macs = [_parse_mac(ap.bssid) for ap in aps]
    parent = list(range(len(aps)))

    def _find(i: int) -> int:
        while parent[i] != i:
            parent[i] = parent[parent[i]]
            i = parent[i]
        return i

    for i in range(len(aps)):
        if macs[i] is None:
            continue
        for j in range(i + 1, len(aps)):
            if macs[j] is None:
                continue
            if _same_radio(aps[i].channel, macs[i], aps[j].channel, macs[j]):
                ri, rj = _find(i), _find(j)
                if ri != rj:
                    parent[rj] = ri

    radio_groups: dict[int, list] = defaultdict(list)
    for i, ap in enumerate(aps):
        radio_groups[_find(i)].append(ap)

    lines.append(
        f"  * Physical radios detected: {len(aps)} virtual BSSID(s) across {len(radio_groups)} physical radio(s)."
    )
    for grp in sorted(radio_groups.values(), key=lambda g: len(g), reverse=True):
        if len(grp) >= 4:
            est_pct = round(len(grp) * 2.7)
            names = [("<hidden>" if a.hidden or not a.ssid else a.ssid) for a in grp[:5]]
            more = ", ..." if len(grp) > 5 else ""
            lines.append(
                f"  * High SSID beacon overhead ({len(grp)} SSIDs on 1 radio, Ch {grp[0].channel}, "
                f"~{est_pct}% idle airtime): {', '.join(names)}{more}"
            )

    if weak_sec:
        examples = ", ".join(f"{n} [{sec}]" for n, sec in weak_sec[:4])
        lines.append(f"  * Legacy/open security seen: {examples}")

    if hidden_count:
        lines.append(f"  * {hidden_count} hidden SSID(s) broadcasting beacons without an SSID.")

    return "\n".join(lines)


def format_channel_report(rep) -> str:
    max_score = max([c.overlap_score for c in rep.channels] + [100])
    lines = [
        f"2.4 GHz Channel Analyzer — {rep.total_aps} AP(s), "
        f"{rep.non_standard_aps} off-1/6/11, RECOMMENDED: Channel {rep.best_channel}",
        f"{'Ch':>2}  {'APs':>3} {'Ovlp':>4} {'Peak':>5} {'Score':>5}  Congestion",
        "-" * 64,
    ]
    for c in rep.channels:
        bar_len = int(round((c.overlap_score / max_score) * 24)) if c.overlap_score else 0
        bar = "#" * max(1 if c.overlap_score else 0, bar_len)
        peak = f"{c.max_rssi}dB" if c.ap_count > 0 else "  -- "
        tag = ""
        if c.channel == rep.best_channel:
            tag = "  <-- BEST (non-overlapping)"
        elif c.channel in (1, 6, 11):
            tag = "  (1/6/11)"
        lines.append(
            f"{c.channel:>2}  {c.ap_count:>3} {c.overlapping_aps:>4} {peak:>5} "
            f"{c.overlap_score:>5}  {bar:<24}{tag}"
        )
    return "\n".join(lines)


def format_link_quality(lq) -> str:
    if not lq.connected:
        return (
            "Wi-Fi Link: NOT CONNECTED\n"
            '  Connect via: sh(\'wifi connect -s "<SSID>" -p "<PASS>" -k 1\')'
        )
    rtt = f"{lq.gateway_rtt_ms} ms" if lq.gateway_rtt_ms >= 0 else "n/a"
    return "\n".join(
        [
            f"Wi-Fi Link: CONNECTED to '{lq.ssid}' ({lq.bssid})",
            f"  Channel / PHY : Ch {lq.channel} | {lq.link_mode} | {lq.security}",
            f"  Signal (RSSI) : {lq.rssi} dBm ({_rssi_label(lq.rssi)}) {_rssi_bar(lq.rssi, 10)}",
            f"  IPv4 / Mask   : {lq.ipv4 or '(pending DHCP)'} / {lq.netmask or '--'}",
            f"  Gateway / RTT : {lq.gateway or '--'} (ping: {rtt})",
            f"  Cached LAN    : {lq.lan_hosts_known} host(s) (run lan_scan() to refresh)",
        ]
    )


def format_lan_hosts(hosts: list) -> str:
    if not hosts:
        return "No LAN hosts discovered."
    lines = [
        f"Discovered {len(hosts)} LAN host(s):",
        f"{'IP':<16} {'MAC':<18} {'Role':<9} {'ICMP'}",
        "-" * 56,
    ]
    for h in hosts:
        role = "GATEWAY" if h.is_gateway else "host"
        icmp = f"reply ({h.rtt_ms} ms)" if h.icmp_reply else "ARP-only"
        lines.append(f"{h.ip:<16} {h.mac or '(unknown)':<18} {role:<9} {icmp}")
    return "\n".join(lines)


def format_ble_scan(devs: list) -> str:
    if not devs:
        return "No BLE devices heard during passive scan."
    lines = [
        f"Heard {len(devs)} BLE device(s) (100% passive scan):",
        f"{'#':>2}  {'Name / Label':<20} {'Address':<17} {'Type':<6} {'Vendor':<10} {'RSSI':>4} {'Signal':<8} {'Pkts':>4}",
        "-" * 82,
    ]
    vendors: dict[str, int] = defaultdict(int)
    pub_count = 0
    rnd_count = 0
    for idx, d in enumerate(devs, 1):
        label = d.name or (f"<{d.vendor}>" if d.vendor else "<anon>")
        if d.addr_type == "public":
            pub_count += 1
        else:
            rnd_count += 1
        if d.vendor:
            vendors[d.vendor] += 1
        vendor_col = d.vendor or (f"0x{d.company_id:04X}" if d.company_id else "--")
        lines.append(
            f"{idx:>2}  {label[:20]:<20} {d.addr:<17} {d.addr_type[:6]:<6} "
            f"{vendor_col[:10]:<10} {d.rssi:>4} {_rssi_bar(d.rssi)} {d.packets:>4}"
        )

    lines.append("")
    lines.append("BLE Insights:")
    lines.append(
        f"  * Address privacy: {rnd_count} random (rotating/private) vs {pub_count} public MAC(s)."
    )
    if vendors:
        top = ", ".join(
            f"{k} ({v})" for k, v in sorted(vendors.items(), key=lambda kv: -kv[1])[:5]
        )
        lines.append(f"  * Recognized vendors: {top}")
    chattiest = max(devs, key=lambda d: d.packets)
    lines.append(
        f"  * Chattiest beacon: {chattiest.name or chattiest.vendor or chattiest.addr} "
        f"({chattiest.packets} adv packets during scan)"
    )
    return "\n".join(lines)


def attach_zephyr_shell(port: str | None, baud: int) -> int:
    """Switches the dongle to native Zephyr shell and attaches a raw terminal.

    Press Ctrl+] (0x1D) to switch the dongle back to Pigweed RPC and exit.
    """
    resolved = detect_port(port)
    with DongleClient(port=resolved, baudrate=baud) as client:
        st = client.set_console_mode(zephyr_shell=True)
        if not st.ok():
            print(f"SetConsoleMode(ZEPHYR_SHELL) failed: {st}", file=sys.stderr)
            return 1

    # Give the dongle 120ms to flush the RPC reply and flip to Zephyr shell.
    time.sleep(0.12)

    ser = serial.Serial(resolved, baudrate=baud, timeout=0, dsrdtr=False, rtscts=False)
    fd_in = sys.stdin.fileno()
    old_tty = termios.tcgetattr(fd_in)
    try:
        tty.setraw(fd_in)
        while True:
            rlist, _, _ = select.select([fd_in, ser.fileno()], [], [], 0.1)
            if ser.fileno() in rlist:
                data = ser.read(4096)
                if data:
                    os.write(sys.stdout.fileno(), data)
            if fd_in in rlist:
                ch = os.read(fd_in, 64)
                if not ch:
                    break
                ser.write(ch)
                if b"\x1d" in ch:
                    time.sleep(0.1)
                    tail = ser.read(4096)
                    if tail:
                        os.write(sys.stdout.fileno(), tail)
                    break
    finally:
        termios.tcsetattr(fd_in, termios.TCSADRAIN, old_tty)
        ser.close()
    return 0


def run_cli_oneshot(client: DongleClient, args: argparse.Namespace) -> int:
    if args.status:
        print(client.status())
        return 0
    if args.view is not None:
        st = client.set_view(args.view)
        print(f"SetView({args.view}) -> {st}")
        return 0 if st.ok() else 1
    if args.pet is not None:
        st = client.set_pet(args.pet, boop=args.boop)
        print(f"SetPet({args.pet}, boop={args.boop}) -> {st}")
        return 0 if st.ok() else 1
    if args.boop:
        st = client.boop_pet()
        print(f"Boop -> {st}")
        return 0 if st.ok() else 1
    if args.scan:
        print(format_wifi_scan(client.scan_wifi()))
        return 0
    if args.channels:
        print(format_channel_report(client.channel_report()))
        return 0
    if args.ble:
        print(format_ble_scan(client.scan_ble()))
        return 0
    if args.link:
        print(format_link_quality(client.link_quality()))
        return 0
    if args.distance:
        if (
            args.target is not None
            or args.dist_kind is not None
            or args.dist_env is not None
            or args.tx_power_1m is not None
        ):
            st = client.set_distance_config(
                target_kind=args.dist_kind or "auto",
                target=args.target or "",
                env=args.dist_env or "indoor",
                tx_power_1m_dbm=args.tx_power_1m or 0,
            )
            if not st.ok():
                print(f"SetDistanceConfig failed: {st}", file=sys.stderr)
                return 1
        d = client.distance_estimate()
        if not d.valid:
            print("No matching RF target yet (run --scan or --ble first).")
            return 0
        kind = "BLE" if d.is_ble else "Wi-Fi"
        print(
            f"Target:   [{kind}] {d.target_label} ({d.target_addr})\n"
            f"Distance: ~{d.distance_cm / 100.0:.1f} m  (band: {d.min_distance_cm / 100.0:.1f}-{d.max_distance_cm / 100.0:.1f} m)\n"
            f"Zone:     {d.zone.upper()}  |  Trend: {d.trend}\n"
            f"RSSI:     {d.rssi_raw} dBm raw / {d.rssi_ema_x10 / 10.0:.1f} dBm EMA  (n={d.path_loss_n_x10 / 10.0:.1f} {d.env}, P1m={d.tx_power_1m_dbm} dBm, samples={d.samples})"
        )
        return 0
    if args.lan:
        st, hosts = client.scan_lan()
        if st is Status.FAILED_PRECONDITION:
            print("Not connected to Wi-Fi; connect first before running a LAN scan.", file=sys.stderr)
            return 1
        if not st.ok():
            print(f"ScanLan failed: {st}", file=sys.stderr)
            return 1
        print(format_lan_hosts(hosts))
        return 0
    if args.cmd is not None:
        resp = client.exec_shell(args.cmd)
        if resp.output:
            print(resp.output, end="" if resp.output.endswith("\n") else "\n")
        if resp.truncated:
            print("[output truncated]", file=sys.stderr)
        return resp.exit_code
    if args.bootrom:
        st = client.reboot_to_bootloader()
        print(f"RebootToBootloader -> {st}")
        return 0 if st.ok() else 1
    if args.sd:
        info = client.sd_info()
        state_str = "MOUNTED" if info.mounted else "NOT MOUNTED"
        print(
            f"microSD:     {state_str} ({info.free_mb} MB free / {info.total_mb} MB total)\n"
            f"RF Logging:  {'ON' if info.logging_enabled else 'OFF'} (interval={info.log_interval_s}s, entries={info.log_entries})\n"
            f"Active Log:  {info.active_log_file or '-'}\n"
            f"Screenshots: {info.screenshots_saved}"
        )
        if info.last_error:
            print(f"Last Error:  {info.last_error}")
        return 0
    if args.sd_mount:
        info = client.sd_mount()
        print(f"Mount -> mounted={info.mounted} ({info.free_mb}/{info.total_mb} MB) {info.last_error}")
        return 0 if info.mounted else 1
    if args.sd_unmount:
        res = client.sd_unmount()
        print(f"Unmount -> ok={res.ok} ({res.message})")
        return 0 if res.ok else 1
    if args.sd_log is not None:
        info = client.sd_set_logging(args.sd_log == "on", args.sd_log_interval or 0)
        print(
            f"RF Logging -> {'ON' if info.logging_enabled else 'OFF'} "
            f"(file={info.active_log_file or '-'}, interval={info.log_interval_s}s)"
        )
        return 0
    if args.sd_log_now:
        info = client.sd_log_now()
        print(f"Snapshot logged -> {info.active_log_file} ({info.log_entries} rows total)")
        return 0 if info.mounted else 1
    if args.sd_shot:
        res = client.sd_screenshot()
        if res.ok:
            print(f"Saved BMP screenshot -> /SD:/{res.path} ({res.size_bytes} B)")
            return 0
        print(f"Screenshot failed: {res.error}", file=sys.stderr)
        return 1
    if args.sd_save_cfg:
        res = client.sd_save_config()
        print(res.message)
        return 0 if res.ok else 1
    if args.sd_load_cfg:
        res = client.sd_load_config()
        print(res.message)
        return 0 if res.ok else 1
    if args.sd_ls is not None:
        st, entries = client.sd_list(args.sd_ls)
        if not st.ok():
            print(f"ListFiles({args.sd_ls!r}) failed: {st}", file=sys.stderr)
            return 1
        print(f"/SD:/{args.sd_ls}")
        for e in entries:
            kind = "<DIR>" if e.is_dir else f"{e.size_bytes:>8d} B"
            print(f"  {kind:>10s}  {e.name}")
        return 0
    if args.sd_get is not None:
        st, data = client.sd_read(args.sd_get)
        if not st.ok():
            print(f"ReadFile({args.sd_get!r}) failed: {st}", file=sys.stderr)
            return 1
        if args.out:
            with open(args.out, "wb") as f:
                f.write(data)
            print(f"Downloaded /SD:/{args.sd_get} -> {args.out} ({len(data)} B)")
        else:
            sys.stdout.buffer.write(data)
        return 0
    if args.sd_put is not None:
        local_path, remote_path = args.sd_put
        n = client.sd_write(local_path, remote_path)
        print(f"Uploaded {local_path} -> /SD:/{remote_path} ({n} B)")
        return 0
    if args.sd_rm is not None:
        res = client.sd_delete(args.sd_rm)
        print(res.message)
        return 0 if res.ok else 1
    if args.sd_format:
        print(
            f"Formatting microSD as FAT32 (max {args.sd_format_mb} MiB, label TDONGLE)..."
        )
        res = client.sd_format(max_size_mb=args.sd_format_mb, confirm=True)
        print(res.message)
        return 0 if res.ok else 1
    if args.usb_drive:
        res = client.enter_usb_drive_mode()
        print(res.message)
        return 0 if res.ok else 1
    if args.usb_exit:
        res = client.exit_usb_drive_mode()
        print(res.message)
        return 0 if res.ok else 1
    if args.ota_info:
        info = client.ota_info()
        print(
            f"Firmware:   {info.fw_version}\n"
            f"MCUboot:    {'ENABLED' if info.mcuboot_enabled else 'DISABLED'} "
            f"({'CONFIRMED' if info.confirmed else 'PENDING CONFIRM'})\n"
            f"Slot1 Max:  {info.slot1_max_bytes // 1024} KB ({info.slot1_max_bytes} B)\n"
            f"Active OTA: {'YES' if info.in_progress else 'no'} "
            f"({info.bytes_written}/{info.total_bytes} B)"
        )
        return 0
    if args.ota_sd is not None:
        print(f"Flashing /SD:/{args.ota_sd} into MCUboot slot1...")
        res = client.ota_apply_sd(args.ota_sd)
        print(res.message)
        return 0 if res.ok else 1
    if args.ota_file is not None:
        last_pct = [-1]

        def _prog(done: int, total: int) -> None:
            pct = (done * 100) // max(1, total)
            if pct >= last_pct[0] + 5 or done == total:
                last_pct[0] = pct
                print(f"\rStreaming OTA: {pct:3d}% ({done // 1024}/{total // 1024} KB)", end="", flush=True)

        res = client.ota_stream_file(args.ota_file, reboot=True, progress_cb=_prog)
        print(f"\n{res.message}")
        return 0 if res.ok else 1
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Pigweed RPC interactive console and Wi-Fi diagnostic CLI for T-Dongle S3."
    )
    parser.add_argument(
        "-p", "--port", default=None, help="Serial port (default: auto-detect Espressif USB-JTAG)"
    )
    parser.add_argument(
        "-b", "--baud", type=int, default=DEFAULT_BAUD, help=f"Baud rate (default: {DEFAULT_BAUD})"
    )
    parser.add_argument("--status", action="store_true", help="Print GetStatus RPC and exit")
    parser.add_argument(
        "--view",
        choices=[
            "pet",
            "overview",
            "channels",
            "waterfall",
            "aps",
            "link",
            "distance",
            "ble",
            "hunt_wifi",
            "hunt_ble",
        ],
        help="Switch LCD view and exit",
    )
    parser.add_argument(
        "--pet", choices=["kitten", "puppy"], help="Switch RF pet species (kitten=Mochi, puppy=Biscuit)"
    )
    parser.add_argument("--boop", action="store_true", help="Boop the RF pet!")
    parser.add_argument("--scan", action="store_true", help="Run 2.4 GHz Wi-Fi scan and exit")
    parser.add_argument(
        "--channels", action="store_true", help="Print 2.4 GHz channel overlap report and exit"
    )
    parser.add_argument(
        "--ble", action="store_true", help="Run passive BLE 5 advertisement scan and exit"
    )
    parser.add_argument(
        "--link", action="store_true", help="Print connected Wi-Fi link quality and exit"
    )
    parser.add_argument(
        "--distance", action="store_true", help="Print RF RSSI distance estimate and exit"
    )
    parser.add_argument(
        "--dist-kind",
        choices=["auto", "wifi", "ble"],
        default=None,
        help="Target radio for --distance (auto, wifi, or ble)",
    )
    parser.add_argument(
        "--target",
        default=None,
        help="Optional SSID/BSSID/BLE name/MAC filter for --distance",
    )
    parser.add_argument(
        "--dist-env",
        choices=["indoor", "open", "dense"],
        default=None,
        help="Path-loss environment preset for --distance (indoor, open, or dense)",
    )
    parser.add_argument(
        "--tx-power-1m",
        type=int,
        default=None,
        help="Optional 1m reference power override in dBm for --distance (0=default)",
    )
    parser.add_argument(
        "--lan", action="store_true", help="Run polite /24 LAN host scan (requires Wi-Fi) and exit"
    )
    parser.add_argument("--cmd", help="Run a single Zephyr shell command via ExecShell and exit")
    parser.add_argument(
        "--shell",
        action="store_true",
        help="Switch dongle to native Zephyr shell and attach terminal (Ctrl+] returns to RPC)",
    )
    parser.add_argument(
        "--bootrom", action="store_true", help="Trigger RebootToBootloader RPC and exit"
    )
    parser.add_argument("--sd", action="store_true", help="Print microSD status & logging info")
    parser.add_argument("--sd-mount", action="store_true", help="Mount microSD card at /SD:")
    parser.add_argument("--sd-unmount", action="store_true", help="Safely unmount /SD:")
    parser.add_argument(
        "--sd-log", choices=["on", "off"], default=None, help="Enable/disable periodic RF CSV logging"
    )
    parser.add_argument(
        "--sd-log-interval", type=int, default=None, help="RF CSV log interval in seconds (2..3600)"
    )
    parser.add_argument("--sd-log-now", action="store_true", help="Log one RF snapshot to CSV now")
    parser.add_argument("--sd-shot", action="store_true", help="Save live LCD 24-bit BMP screenshot to SD")
    parser.add_argument("--sd-save-cfg", action="store_true", help="Save settings to /SD:/config.ini")
    parser.add_argument("--sd-load-cfg", action="store_true", help="Reload settings from /SD:/config.ini")
    parser.add_argument(
        "--sd-ls", nargs="?", const="", default=None, help="List files in /SD:/[path]"
    )
    parser.add_argument("--sd-get", default=None, help="Download a file from /SD:/<path>")
    parser.add_argument("-o", "--out", default=None, help="Output file path for --sd-get")
    parser.add_argument(
        "--sd-put",
        nargs=2,
        metavar=("LOCAL", "REMOTE"),
        default=None,
        help="Upload a local file to /SD:/<REMOTE> (creates parent directories)",
    )
    parser.add_argument("--sd-rm", default=None, help="Delete a file at /SD:/<path>")
    parser.add_argument(
        "--sd-format",
        action="store_true",
        help="Erase and format the inserted microSD card as MBR + FAT32 (default 8 GiB max)",
    )
    parser.add_argument(
        "--sd-format-mb",
        type=int,
        default=8192,
        help="Max FAT32 partition size in MiB for --sd-format (default: 8192 = 8 GiB)",
    )
    parser.add_argument(
        "--usb-drive",
        action="store_true",
        help="Unmount /SD: and reboot into Composite USB Flash Drive + CDC-ACM RPC mode",
    )
    parser.add_argument(
        "--usb-exit",
        action="store_true",
        help="Exit USB Flash Drive mode cleanly and reboot back into RF Lab mode",
    )
    parser.add_argument("--ota-info", action="store_true", help="Print MCUboot OTA slot info")
    parser.add_argument(
        "--ota-sd",
        nargs="?",
        const="update.bin",
        default=None,
        help="Flash signed MCUboot image from /SD:/[update.bin] into slot1 and reboot",
    )
    parser.add_argument(
        "--ota-file",
        default=None,
        help="Stream a local zephyr.signed.bin into MCUboot slot1 over Pigweed RPC and reboot",
    )
    args = parser.parse_args()

    if args.shell:
        return attach_zephyr_shell(args.port, args.baud)

    oneshot = any(
        [
            args.status,
            args.view is not None,
            args.pet is not None,
            args.boop,
            args.scan,
            args.channels,
            args.ble,
            args.link,
            args.distance,
            args.lan,
            args.cmd is not None,
            args.bootrom,
            args.sd,
            args.sd_mount,
            args.sd_unmount,
            args.sd_log is not None,
            args.sd_log_now,
            args.sd_shot,
            args.sd_save_cfg,
            args.sd_load_cfg,
            args.sd_ls is not None,
            args.sd_get is not None,
            args.sd_put is not None,
            args.sd_rm is not None,
            args.sd_format,
            args.usb_drive,
            args.usb_exit,
            args.ota_info,
            args.ota_sd is not None,
            args.ota_file is not None,
        ]
    )

    with DongleClient(port=args.port, baudrate=args.baud) as client:
        if oneshot:
            return run_cli_oneshot(client, args)

        def sh(command: str) -> str:
            resp = client.exec_shell(command)
            if resp.output:
                print(resp.output, end="" if resp.output.endswith("\n") else "\n")
            if resp.truncated:
                print("[output truncated]")
            if resp.exit_code != 0:
                print(f"(exit_code={resp.exit_code})")
            return resp.output

        def scan() -> list:
            aps = client.scan_wifi()
            print(format_wifi_scan(aps))
            return aps

        def channels():
            rep = client.channel_report()
            print(format_channel_report(rep))
            return rep

        def ble() -> list:
            devs = client.scan_ble()
            print(format_ble_scan(devs))
            return devs

        def link():
            lq = client.link_quality()
            print(format_link_quality(lq))
            return lq

        def lan_scan() -> list:
            st, hosts = client.scan_lan()
            if st is Status.FAILED_PRECONDITION:
                print("Not connected to Wi-Fi; connect first.")
                return []
            if not st.ok():
                print(f"ScanLan failed: {st}")
                return []
            print(format_lan_hosts(hosts))
            return hosts

        local_vars = {
            "device": client,
            "rpcs": client.rpcs,
            "status": client.status,
            "view": client.set_view,
            "pet": client.set_pet,
            "boop": client.boop_pet,
            "led": client.set_led,
            "led_mood": client.led_rainbow,
            "led_rainbow": client.led_rainbow,
            "msg": client.display_message,
            "sh": sh,
            "scan": scan,
            "channels": channels,
            "ble": ble,
            "link": link,
            "distance": client.distance_estimate,
            "set_distance": client.set_distance_config,
            "lan_scan": lan_scan,
            "sd": client.sd_info,
            "sd_log": client.sd_set_logging,
            "sd_shot": client.sd_screenshot,
            "sd_ls": client.sd_list,
            "sd_read": client.sd_read,
            "sd_save_cfg": client.sd_save_config,
            "sd_format": client.sd_format,
            "usb_drive": client.enter_usb_drive_mode,
            "usb_exit": client.exit_usb_drive_mode,
            "shell_mode": lambda: client.set_console_mode(zephyr_shell=True),
            "bootrom": client.reboot_to_bootloader,
        }

        DEVICE_LOG.setLevel(logging.INFO)
        console = PwConsoleEmbed(
            global_vars=local_vars,
            local_vars=local_vars,
            loggers={"Device Logs": [DEVICE_LOG]},
            repl_startup_message=WELCOME_MESSAGE,
            app_title="T-Dongle S3 Console",
        )
        console.setup_python_logging()
        console.embed()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
