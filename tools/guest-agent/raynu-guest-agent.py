#!/usr/bin/env python3
"""RayNu-V B11 guest agent. Python 3 stdlib only. Talks GA1 on /dev/ttyS1."""

from __future__ import annotations

import os
import socket
import struct
import subprocess
import sys
import time

PORT = os.environ.get("RAYNU_AGENT_PORT", "/dev/ttyS1")
PING_SECS = 10
VERSION = 1
WRITE_TRIES = 64
RX_CAP = 4096


def open_port(path: str):
    import termios
    import tty

    fd = os.open(path, os.O_RDWR | os.O_NOCTTY | os.O_NONBLOCK)
    attrs = termios.tcgetattr(fd)
    tty.setraw(fd)
    attrs = termios.tcgetattr(fd)
    attrs[4] = termios.B115200
    attrs[5] = termios.B115200
    attrs[2] = (attrs[2] | termios.CLOCAL | termios.CREAD) & ~termios.CSIZE
    attrs[2] |= termios.CS8
    attrs[2] &= ~(termios.PARENB | termios.CSTOPB)
    termios.tcsetattr(fd, termios.TCSANOW, attrs)
    return fd


def write_line(fd: int, line: str) -> None:
    data = (line.rstrip("\r\n") + "\n").encode("ascii", "replace")
    off = 0
    for _ in range(WRITE_TRIES):
        if off >= len(data):
            return
        try:
            n = os.write(fd, data[off:])
        except BlockingIOError:
            time.sleep(0.01)
            continue
        if n <= 0:
            time.sleep(0.01)
            continue
        off += n


def drain_tx(fd: int) -> None:
    import termios

    try:
        termios.tcdrain(fd)
    except OSError:
        pass


def hostname() -> str:
    try:
        name = socket.gethostname()
    except OSError:
        return ""
    out = []
    for ch in name:
        if ch.isalnum() or ch in "._-":
            out.append(ch)
        if len(out) >= 63:
            break
    return "".join(out)


def ipv4_ok(ip: str) -> bool:
    parts = ip.split(".")
    if len(parts) != 4:
        return False
    try:
        octs = [int(p) for p in parts]
    except ValueError:
        return False
    if any(o < 0 or o > 255 for o in octs):
        return False
    if octs == [0, 0, 0, 0] or octs[0] == 127 or octs == [255, 255, 255, 255]:
        return False
    if octs[0] == 169 and octs[1] == 254:
        return False
    return True


def list_ipv4() -> list[str]:
    found: list[str] = []
    try:
        out = subprocess.check_output(
            ["ip", "-4", "-o", "addr"], text=True, stderr=subprocess.DEVNULL
        )
        for line in out.splitlines():
            bits = line.split()
            for i, tok in enumerate(bits):
                if tok == "inet" and i + 1 < len(bits):
                    ip = bits[i + 1].split("/")[0]
                    if ipv4_ok(ip) and ip not in found:
                        found.append(ip)
    except (OSError, subprocess.CalledProcessError):
        found.extend(_ioctl_ipv4())
    return found[:4]


def _ioctl_ipv4() -> list[str]:
    found: list[str] = []
    try:
        import fcntl
    except ImportError:
        return found
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    try:
        for _idx, name in socket.if_nameindex():
            try:
                req = struct.pack("256s", name.encode("ascii")[:15])
                raw = fcntl.ioctl(sock.fileno(), 0x8915, req)  # SIOCGIFADDR
                ip = socket.inet_ntoa(raw[20:24])
            except OSError:
                continue
            if ipv4_ok(ip) and ip not in found:
                found.append(ip)
    finally:
        sock.close()
    return found


def report_ip(fd: int) -> None:
    ips = list_ipv4()
    host = hostname()
    body = "none" if not ips else ",".join(ips)
    extra = f" host={host}" if host else ""
    write_line(fd, f"GA1 IP {body}{extra}")


def set_time(unix_s: int) -> str:
    now = int(time.time())
    if abs(now - unix_s) <= 1:
        return "skip"
    ts = time.strftime("%Y-%m-%d %H:%M:%S", time.gmtime(unix_s))
    rc = subprocess.call(["date", "-u", "-s", ts])
    return "ok" if rc == 0 else "err"


def power(kind: str) -> None:
    if kind == "shutdown":
        if subprocess.call(["systemctl", "poweroff"]) != 0:
            subprocess.call(["poweroff"])
    else:
        if subprocess.call(["systemctl", "reboot"]) != 0:
            subprocess.call(["reboot"])


def handle(fd: int, line: str) -> None:
    parts = line.strip().split()
    if len(parts) < 2 or parts[0] != "GA1":
        return
    cmd = parts[1]
    if cmd == "TIME" and len(parts) >= 3 and parts[2] != "unavailable":
        try:
            status = set_time(int(parts[2]))
            write_line(fd, f"GA1 ACK TIME {status}")
        except ValueError:
            write_line(fd, "GA1 ACK TIME bad")
    elif cmd == "SHUTDOWN":
        write_line(fd, "GA1 ACK SHUTDOWN")
        drain_tx(fd)
        power("shutdown")
    elif cmd == "REBOOT":
        write_line(fd, "GA1 ACK REBOOT")
        drain_tx(fd)
        power("reboot")
    elif cmd == "PONG":
        return


def main() -> int:
    try:
        fd = open_port(PORT)
    except OSError as exc:
        print(f"raynu-guest-agent: cannot open {PORT}: {exc}", file=sys.stderr)
        return 1
    host = hostname()
    hello = f"GA1 HELLO linux {VERSION}"
    if host:
        hello += f" host={host}"
    write_line(fd, hello)
    report_ip(fd)
    buf = b""
    last_ping = time.monotonic()
    seq = 0
    try:
        while True:
            now = time.monotonic()
            if now - last_ping >= PING_SECS:
                seq += 1
                write_line(fd, f"GA1 PING {seq}")
                report_ip(fd)
                last_ping = now
            try:
                chunk = os.read(fd, 256)
            except BlockingIOError:
                chunk = b""
            if chunk:
                buf += chunk
                if len(buf) > RX_CAP:
                    buf = b""
                while b"\n" in buf:
                    raw, buf = buf.split(b"\n", 1)
                    handle(fd, raw.decode("ascii", "replace"))
            else:
                time.sleep(0.2)
    finally:
        os.close(fd)
    return 0


if __name__ == "__main__":
    sys.exit(main())
