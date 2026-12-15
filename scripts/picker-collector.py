#!/usr/bin/env python3
"""PTY and tmux support for picker-perf.py."""

import contextlib
import fcntl
import json
import math
import os
from pathlib import Path
import pty
import re
import select
import shlex
import signal
import struct
import subprocess
import sys
import termios
import time
import traceback
import tty
import uuid

END = b"\x1b[?25h"
ANSI = re.compile(rb"\x1b\[[0-?]*[ -/]*[@-~]")
LIMIT = 16_000_000


def distribution(samples):
    values = sorted(samples)
    assert values, "no observations"
    return {name: values[math.ceil(len(values) * q) - 1]
            for name, q in (("p50", .50), ("p95", .95),
                            ("p99", .99), ("max", 1))}


def calibration():
    master, slave = pty.openpty()
    tty.setraw(slave)
    samples = []
    try:
        for _ in range(1000):
            start = time.perf_counter_ns()
            assert os.write(master, b"x") == 1
            assert os.read(slave, 1) == b"x"
            assert os.write(slave, b"y") == 1
            assert os.read(master, 1) == b"y"
            samples.append(time.perf_counter_ns() - start)
    finally:
        os.close(master)
        os.close(slave)
    return samples


class Editor:
    def __init__(self, binary, directory):
        self.directory = directory
        self.pending = b""
        self.received = 0
        self.socket = str(directory / "editor.sock")
        self.raw = (directory / "terminal.ansi").open("wb")
        self.attempts = (directory / "samples.jsonl").open("w")
        self.samples = []
        self.signature = None
        self.shape = None
        mode = os.environ.get("REOVIM_PERF_PROBES", "all")
        self.pid, self.fd = pty.fork()
        if self.pid == 0:
            os.environ["REOVIM_PERF_PROBES"] = mode
            os.environ["TERM"] = "xterm-256color"
            os.environ["XDG_CONFIG_HOME"] = str(directory / "config")
            os.environ["XDG_DATA_HOME"] = str(directory / "data")
            os.environ["XDG_CACHE_HOME"] = str(directory / "cache")
            os.environ["XDG_RUNTIME_DIR"] = str(directory / "run")
            os.environ.pop("NO_COLOR", None)
            os.execv(binary, [binary, "--socket", self.socket,
                              str(directory / "fixture.rs")])
        fcntl.ioctl(self.fd, termios.TIOCSWINSZ,
                    struct.pack("HHHH", 24, 80, 0, 0))

    def semantic(self, frame):
        shapes = re.findall(rb"\x1b\[([26]) q", frame)
        if shapes:
            self.shape = shapes[-1]
        cursors = re.findall(rb"\x1b\[(\d+);(\d+)H", frame)
        assert cursors, "frame lacks final cursor placement"
        return ANSI.sub(b"", frame), cursors[-1], self.shape

    def changed_frame(self, started, attempt, deadline):
        duplicates = attempt.setdefault("preceding_identical_frames_ns", [])
        while True:
            frame = self.frame(deadline)
            signature = self.semantic(frame)
            if signature != self.signature:
                self.signature = signature
                return frame
            duplicates.append(self.received - started)
            if len(duplicates) > 128 or time.monotonic() > deadline:
                raise RuntimeError("no changed frame for input")

    def close(self):
        try:
            os.kill(self.pid, signal.SIGTERM)
        except ProcessLookupError:
            pass
        deadline = time.monotonic() + 2
        while time.monotonic() < deadline:
            waited, _ = os.waitpid(self.pid, os.WNOHANG)
            if waited:
                break
            time.sleep(.01)
        else:
            os.kill(self.pid, signal.SIGKILL)
            os.waitpid(self.pid, 0)
        os.close(self.fd)
        self.raw.close()
        self.attempts.close()


def result_code(result):
    if "error" in result:
        return 2
    return 0 if result["success"] else 1


def publish_result(directory, result):
    temporary = directory / ".result.tmp"
    temporary.write_text(json.dumps(result, indent=2))
    temporary.replace(directory / "result.json")


def main(script, pane):
    if sys.argv[1:] == ["--self-test"]:
        assert result_code({"success": True}) == 0
        assert result_code({"success": False}) == 1
        assert result_code({"success": False, "error": "timeout"}) == 2
        assert distribution(range(1, 101)) == {
            "p50": 50, "p95": 95, "p99": 99, "max": 100}
        decoder = Editor.__new__(Editor)
        decoder.shape = None
        first = decoder.semantic(b"\x1b[Hfn\x1b[1;2H\x1b[6 q" + END)
        assert first == decoder.semantic(b"\x1b[Hfn\x1b[1;2H" + END)
        assert first != decoder.semantic(b"\x1b[Hfn\x1b[1;3H" + END)
        assert len(calibration()) == 1000
        return 0
    if len(sys.argv) == 4 and sys.argv[1] == "--pane":
        directory = Path(sys.argv[3])
        with (directory / "collector.log").open("w") as log:
            with contextlib.redirect_stderr(log):
                try:
                    return pane(sys.argv[2], directory)
                except BaseException:
                    publish_result(directory, {
                        "success": False, "error": traceback.format_exc()})
                    return 2
    if len(sys.argv) != 3:
        raise SystemExit("picker-perf.py BINARY ARTIFACT-DIR")
    binary = str(Path(sys.argv[1]).resolve(strict=True))
    mode = os.environ.get("REOVIM_PERF_PROBES", "all")
    assert mode in ("all", "off"), mode
    directory = Path(sys.argv[2]).resolve()
    directory.mkdir(parents=True, exist_ok=False)
    server = "picker-perf-" + uuid.uuid4().hex[:12]
    tmux = ["tmux", "-L", server]
    command = shlex.join([sys.executable, str(Path(script).resolve()),
                          "--pane", binary, str(directory)])
    try:
        subprocess.run(tmux + ["new-session", "-d", "-x", "80", "-y", "24",
                               "-s", "evidence", command], check=True)
        subprocess.run(tmux + ["set-window-option", "-t", "evidence",
                               "remain-on-exit", "on"], check=True,
                       capture_output=True)
        deadline = time.monotonic() + 900
        while not (directory / "result.json").exists():
            if time.monotonic() > deadline:
                raise TimeoutError("collector exceeded 15 minutes")
            alive = subprocess.run(
                tmux + ["display-message", "-p", "-t", "evidence",
                        "#{pane_dead}"], capture_output=True)
            if alive.returncode or alive.stdout.strip() == b"1":
                if not (directory / "result.json").exists():
                    raise RuntimeError("collector pane died without result")
            time.sleep(.05)
        result = json.loads((directory / "result.json").read_text())
        capture = subprocess.check_output(
            tmux + ["capture-pane", "-p", "-e", "-t", "evidence"])
        (directory / "tmux.ansi").write_bytes(capture)
        print(json.dumps(result, indent=2))
        return result_code(result)
    finally:
        subprocess.run(tmux + ["kill-server"], capture_output=True)
