#!/usr/bin/env python3
"""Measure a real editor PTY inside tmux; retain every attempt.

Usage: scripts/syntax-perf.py BINARY ARTIFACT-DIR
REOVIM_PERF_BASELINE=1 omits cells for the unchanged-editor baseline.
REOVIM_PERF_PROBES=all|off|parse|query|present selects detailed probes.
The workload measures inserts, scrolling, saves, minibuffer and incsearch.
"""

import errno
import contextlib
import fcntl
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import pty
import re
import resource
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
ROOT = Path(__file__).resolve().parent.parent


def source_frame(frame):
    first, separator, rest = frame.partition(b"\r\n")
    if separator and ANSI.sub(b"", first) == b"*fixture.rs":
        return rest
    return frame


def distribution(samples):
    values = sorted(samples)
    assert values, "no successful observations"
    return {name: values[math.ceil(len(values) * q) - 1]
            for name, q in [("p50", .50), ("p95", .95),
                            ("p99", .99), ("max", 1)]}


def fixture():
    corpus = (ROOT / "kernel/abi/tests/syntax/corpus/rust.rs").read_bytes()
    text = b"f\n"
    while len(text) + len(corpus) < 40 * 1024:
        text += corpus
    text += b"//"
    return text.ljust(40 * 1024 - 1, b" ") + b"\n"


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


def process_state(pid):
    proc = Path(f"/proc/{pid}")
    return {name: (proc / name).read_text() for name in ("status", "stat")}


class Editor:
    def __init__(self, binary, directory, baseline):
        self.binary, self.directory = binary, directory
        self.baseline = baseline
        self.pending = b""
        self.received = 0
        self.socket = str(directory / "editor.sock")
        self.raw = (directory / "terminal.ansi").open("wb")
        self.attempts = (directory / "samples.jsonl").open("w")
        self.previous = None
        self.counter_paths = {}
        self.reader = None
        self.reader_log = None
        self.reader_buffer = b""
        self.samples = []
        self.insert_edits = 0
        mode = os.environ.get("REOVIM_PERF_PROBES", "all")
        self.active = {
            "syntax.incremental_parse": mode in ("all", "parse"),
            "syntax.query": mode in ("all", "query"),
            "present.frame": mode in ("all", "present"),
            "present.handoff": mode in ("all", "present"),
            "present.input": mode in ("all", "present"),
        }
        self.signature = None
        self.shape = None
        self.pid, self.fd = pty.fork()
        if self.pid == 0:
            os.environ["TERM"] = "xterm-256color"
            os.environ["XDG_CONFIG_HOME"] = str(directory / "config")
            os.environ["XDG_RUNTIME_DIR"] = str(directory / "run")
            os.environ.pop("NO_COLOR", None)
            os.execv(binary, [binary, "--socket", self.socket,
                              str(directory / "fixture.rs")])
        fcntl.ioctl(self.fd, termios.TIOCSWINSZ,
                    struct.pack("HHHH", 24, 80, 0, 0))

    def start(self):
        frame = self.frame()
        self.signature = self.semantic(frame)
        (self.directory / "chrome.json").write_text(json.dumps({
            "bufferline": source_frame(frame) != frame,
            "statusline": b"fixture.rs  1:1  r" in ANSI.sub(b"", frame),
        }))
        (self.directory / "open.ansi").write_bytes(frame)
        if not self.baseline:
            for cell, path in [
                ("syntax", "/module/syntax/perf"),
                ("present", "/session/1/client/1/self/dev/present"),
            ]:
                answer = self.command("stat", path)
                fields = dict(line.split(None, 1) for line in
                              answer.decode().splitlines() if line.strip())
                self.counter_paths[cell] = "rd:" + str(int(fields["rd"]))
            (self.directory / "counter-bindings.json").write_text(
                json.dumps(self.counter_paths, indent=2))
            self.reader_log = (self.directory / "observer.stderr").open("wb")
            self.reader = subprocess.Popen(
                [self.binary, "cli", "--socket", self.socket, "--color=never"],
                stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                stderr=self.reader_log, bufsize=0)

    def semantic(self, frame):
        shapes = re.findall(rb"\x1b\[([26]) q", frame)
        if shapes:
            self.shape = shapes[-1]
        cursors = re.findall(rb"\x1b\[(\d+);(\d+)H", frame)
        assert cursors, "frame lacks final cursor placement"
        return ANSI.sub(b"", frame), cursors[-1], self.shape

    def frame(self):
        deadline = time.monotonic() + 5
        received = self.received
        while END not in self.pending:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError("no complete editor frame within 5 seconds")
            ready, _, _ = select.select([self.fd], [], [], remaining)
            if not ready:
                continue
            try:
                chunk = os.read(self.fd, 65536)
            except OSError as error:
                if error.errno == errno.EIO:
                    raise RuntimeError("editor closed before frame") from error
                raise
            if not chunk:
                raise RuntimeError("editor EOF before frame")
            received = time.perf_counter_ns()
            self.raw.write(chunk)
            self.raw.flush()
            os.write(sys.stdout.fileno(), chunk)
            self.pending += chunk
            if len(self.pending) > 2 * 1024 * 1024:
                raise RuntimeError("frame exceeded 2 MiB collector bound")
        frame, self.pending = self.pending.split(END, 1)
        self.received = received
        return frame + END

    def changed_frame(self, started, attempt):
        duplicates = attempt.setdefault("preceding_identical_frames_ns", [])
        deadline = time.monotonic() + 5
        while True:
            frame = self.frame()
            signature = self.semantic(frame)
            if signature != self.signature:
                self.signature = signature
                return frame
            duplicates.append(self.received - started)
            if len(duplicates) > 128 or time.monotonic() > deadline:
                raise RuntimeError("no changed frame for input")

    def command(self, *args):
        answer = subprocess.run(
            [self.binary, "cli", "--socket", self.socket,
             "--color=never", *args],
            capture_output=True, timeout=5)
        if answer.returncode:
            (self.directory / "observer-error.json").write_text(json.dumps({
                "args": args, "exit": answer.returncode,
                "stdout": answer.stdout.decode(errors="replace"),
                "stderr": answer.stderr.decode(errors="replace")}, indent=2))
            raise RuntimeError("observer CLI failed; see observer-error.json")
        return answer.stdout

    def counters(self):
        result = {}
        paths = " ".join(json.dumps(p) for p in self.counter_paths.values())
        line = "cat " + paths
        self.reader.stdin.write(line.encode() + b"\n")
        self.reader.stdin.flush()
        answer = self.counter_reply()
        for line in answer.decode().splitlines():
            if not line.strip():
                continue
            key, value = line.split()
            root = key.split(".", 1)[0]
            if root in ("fresh_parse", "incremental_parse", "query",
                        "clock_failures", "enabled"):
                cell = "syntax"
            else:
                assert root in (
                    "frame", "handoff", "input", "same", "quit"), key
                cell = "present"
            result[f"{cell}.{key}"] = int(value)
        return result

    def counter_reply(self):
        deadline = time.monotonic() + 5
        while True:
            end = re.search(rb"(?m)^input\.max_ns \d+\n", self.reader_buffer)
            if end:
                reply, self.reader_buffer = (self.reader_buffer[:end.end()],
                                             self.reader_buffer[end.end():])
                return reply
            remaining = deadline - time.monotonic()
            if remaining <= 0 or self.reader.poll() is not None:
                raise RuntimeError("observer failed; see observer.stderr")
            ready, _, _ = select.select([self.reader.stdout], [], [], remaining)
            if not ready:
                continue
            chunk = os.read(self.reader.stdout.fileno(), 4096)
            if not chunk:
                raise RuntimeError("observer EOF; see observer.stderr")
            self.reader_buffer += chunk
            if len(self.reader_buffer) > 32768:
                raise RuntimeError("observer response exceeded 32 KiB")

    def counted(self, delta, stage, expected):
        expected = expected if self.active[stage] else 0
        assert delta[stage + ".attempts"] == expected, (stage, delta)
        assert delta[stage + ".timed"] == expected, (stage, delta)
        assert delta[stage + ".failures"] == 0, (stage, delta)

    def key(self, key, operation="setup", expected=None, measured=False):
        attempt = {"operation": operation, "key_hex": key.hex(),
                   "measured": measured, "success": False}
        try:
            before = self.signature
            observe = not self.baseline and operation != "setup"
            if observe and self.previous is None:
                self.previous = self.counters()
            if self.pending:
                raise RuntimeError("unattributed bytes before input")
            started = time.perf_counter_ns()
            if os.write(self.fd, key) != len(key):
                raise RuntimeError("partial input write")
            frame = self.changed_frame(started, attempt)
            attempt["endpoint_ns"] = self.received - started
            plain = ANSI.sub(b"", source_frame(frame))
            if expected is not None:
                assert plain.startswith(expected), (expected, plain[:120])
            if operation == "scroll":
                pattern = rb"fixture\.rs\s+(\d+):\d+\s+r\d+"
                old = re.search(pattern, before[0])
                new = re.search(pattern, plain)
                assert old and new, "scroll frame lacks source position"
                assert int(new[1]) == int(old[1]) + 1, (old[0], new[0])
            if observe:
                now = self.counters()
                attempt["counters"] = now
                delta = {k: now[k] - self.previous[k] for k in now
                         if k.endswith(("attempts", "failures", "timed",
                                        "total_ns"))}
                attempt["delta"] = delta
                for stage in (
                        "present.input", "present.frame", "present.handoff"):
                    self.counted(delta, stage, 1)
                assert all(v == 0 for k, v in delta.items()
                           if k.endswith("failures")), delta
                assert now["syntax.clock_failures"] == 0
                if operation == "scroll":
                    assert delta["syntax.incremental_parse.attempts"] == 0
                    self.counted(delta, "syntax.query", 1)
                if operation in ("insert", "backspace"):
                    self.counted(delta, "syntax.incremental_parse", 1)
                    # The 256-edit draft flush acknowledges via an empty query.
                    queries = 2 if self.insert_edits == 256 else 1
                    self.counted(delta, "syntax.query", queries)
                    self.insert_edits = (self.insert_edits % 256) + 1
                    if all(self.active[s] for s in (
                            "syntax.incremental_parse", "syntax.query")):
                        assert (now["syntax.query.generation"] ==
                                now["syntax.incremental_parse.generation"] + 1)
                        assert (now["syntax.query.view"] ==
                                now["syntax.incremental_parse.view"])
                if operation.startswith(("minibuffer_", "incsearch_")):
                    assert delta["syntax.incremental_parse.attempts"] == 0
                    assert self.signature[1][0] == b"24", self.signature
                attempt["stages_ns"] = {
                    stage: now[stage + ".last_ns"]
                    for stage in ["syntax.incremental_parse", "syntax.query",
                                  "present.frame", "present.handoff",
                                  "present.input"]
                    if delta[stage + ".attempts"] == 1 and
                    delta[stage + ".timed"] == 1}
                attempt["stage_work_ns"] = {
                    stage: delta[stage + ".total_ns"]
                    for stage in ["syntax.incremental_parse", "syntax.query",
                                  "present.frame", "present.handoff",
                                  "present.input"]
                    if delta[stage + ".attempts"] > 0 and
                    delta[stage + ".timed"] == delta[stage + ".attempts"]}
                self.previous = now
            else:
                self.previous = None
            if expected == b"fn":
                assert b"\x1b[35mfn\x1b[0m" in source_frame(frame).split(b"\r\n", 1)[0]
            if expected == b"f\r\n":
                assert b"\x1b[35m" not in source_frame(frame).split(b"\r\n", 1)[0]
            attempt["success"] = True
        except BaseException as error:
            attempt["error"] = repr(error)
            raise
        finally:
            self.attempts.write(json.dumps(attempt) + "\n")
            self.attempts.flush()
            self.samples.append(attempt)
        return frame

    def close(self):
        if self.reader:
            self.reader.stdin.close()
            try:
                self.reader.wait(timeout=2)
            except subprocess.TimeoutExpired:
                self.reader.kill()
                self.reader.wait()
            self.reader.stdout.close()
        if self.reader_log:
            self.reader_log.close()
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


    def burst(self):
        attempt = {"operation": "burst", "measured": False, "success": False,
                   "key_hex": "6e7f", "frames_ns": []}
        try:
            before = self.counters() if not self.baseline else None
            started = time.perf_counter_ns()
            assert os.write(self.fd, b"n\x7f") == 2
            for expected in (b"fn\r\n", b"f\r\n"):
                frame = self.changed_frame(started, attempt)
                attempt["frames_ns"].append(self.received - started)
                assert ANSI.sub(b"", source_frame(frame)).startswith(expected), frame[:160]
            attempt["endpoint_ns"] = attempt["frames_ns"][-1]
            if before is not None:
                after = self.counters()
                delta = {k: after[k] - before[k] for k in after
                         if k.endswith(("attempts", "failures", "timed",
                                        "total_ns"))}
                attempt["counters"], attempt["delta"] = after, delta
                for stage in (
                        "syntax.incremental_parse", "syntax.query",
                        "present.frame", "present.handoff", "present.input"):
                    self.counted(delta, stage, 2)
                attempt["stage_work_ns"] = {
                    stage: delta[stage + ".total_ns"]
                    for stage in (
                        "syntax.incremental_parse", "syntax.query",
                        "present.frame", "present.handoff", "present.input")
                    if delta[stage + ".timed"] == 2}
            attempt["success"] = True
        except BaseException as error:
            attempt["error"] = repr(error)
            raise
        finally:
            self.attempts.write(json.dumps(attempt) + "\n")
            self.attempts.flush()
            self.samples.append(attempt)


def minibuffer_workload(editor, directory):
    editor.key(b"\x1b")
    buffer = "/session/1/client/1/self/dev/buffers/0"
    before = editor.command("cat", buffer)
    (directory / "minibuffer-buffer-before.txt").write_bytes(before)
    for label, prefix, operation in (
            (b":", b"set ", "minibuffer"), (b"/", b"", "incsearch")):
        editor.key(label)
        for key in prefix:
            editor.key(bytes([key]))
        for index in range(210):
            time.sleep(.001 + (index % 5) * .001)
            frame = editor.key(b"f", operation + "_insert",
                               measured=index >= 10)
            shown = ANSI.sub(b"", frame).split(b"\r\n")[-1]
            assert shown == label + prefix + b"f", shown
            if index == 10:
                (directory / (operation + ".ansi")).write_bytes(frame)
            frame = editor.key(b"\x7f", operation + "_backspace",
                               measured=index >= 10)
            shown = ANSI.sub(b"", frame).split(b"\r\n")[-1]
            assert shown == label + prefix, shown
        editor.key(b"\x1b")
    after = editor.command("cat", buffer)
    (directory / "minibuffer-buffer-after.txt").write_bytes(after)
    assert after == before, "minibuffer typing changed Buffer text"


def pane(binary, directory):
    baseline = os.environ.get("REOVIM_PERF_BASELINE") == "1"
    original = fixture()
    (directory / "fixture.rs").write_bytes(original)
    clock_probes = []
    for _ in range(1000):
        start = time.perf_counter_ns()
        clock_probes.append(time.perf_counter_ns() - start)
    environment = {
        "binary": binary, "platform": platform.platform(),
        "python": sys.version,
        "clock": vars(time.get_clock_info("perf_counter")),
        "probe_mode": os.environ.get("REOVIM_PERF_PROBES", "all"),
        "baseline": baseline, "clock_pairs_ns": clock_probes,
        "fixture_bytes": len(original), "terminal": "tmux, 80x24, child PTY",
        "endpoint": "before PTY write to complete cursor-show frame received",
        "counts": {"insert_pairs": 200, "scroll": 200, "save": 100,
                   "burst_pairs": 100, "idle_seconds": .25,
                   "minibuffer_pairs": 0 if baseline else 200,
                   "incsearch_pairs": 0 if baseline else 200},
        "loadavg": os.getloadavg(),
        "binary_sha256": hashlib.sha256(Path(binary).read_bytes()).hexdigest(),
        "collector_pty_roundtrip_ns": calibration(),
        "source_head": subprocess.check_output(
            ["git", "-C", str(ROOT), "rev-parse", "HEAD"], text=True).strip(),
    }
    (directory / "source.patch").write_bytes(subprocess.check_output(
        ["git", "-C", str(ROOT), "diff", "HEAD", "--binary"]))
    (directory / "environment.json").write_text(
        json.dumps(environment, indent=2))
    editor = None
    result = {"success": False}
    try:
        editor = Editor(binary, directory, baseline)
        editor.start()
        idle = {"before": process_state(editor.pid)}
        time.sleep(.25)
        idle["after"] = process_state(editor.pid)
        (directory / "idle.json").write_text(json.dumps(idle, indent=2))
        editor.key(b"A")
        for index in range(210):
            # Vary arrival relative to idle work; this pause is outside timing.
            time.sleep(.001 + (index % 5) * .001)
            frame = editor.key(b"n", "insert", b"fn", index >= 10)
            if index == 10:
                (directory / "live-insert.ansi").write_bytes(frame)
            editor.key(b"\x7f", "backspace", b"f\r\n", index >= 10)
        editor.key(b"n", expected=b"fn")
        editor.key(b"\x1b")
        (directory / "undo.ansi").write_bytes(
            editor.key(b"u", expected=b"f\r\n"))
        editor.key(b"\x12", expected=b"fn")
        # Move below the viewport before timing sustained scrolling.
        for _ in range(30):
            editor.key(b"j")
        for _ in range(200):
            editor.key(b"j", "scroll", measured=True)
        for _ in range(100):
            editor.key(b":")
            editor.key(b"w")
            editor.key(b"\r", "save", measured=True)
            assert ((directory / "fixture.rs").read_bytes() ==
                    b"fn" + original[1:])
        for key in (b":", b"1", b"\r", b"A", b"\x7f"):
            editor.key(key)
        for _ in range(100):
            editor.burst()
        operations = ["insert", "backspace", "scroll", "save"]
        if not baseline:
            minibuffer_workload(editor, directory)
            operations += ["minibuffer_insert", "minibuffer_backspace",
                           "incsearch_insert", "incsearch_backspace"]
        measured = [s for s in editor.samples if s["measured"]]
        result["operations"] = {
            op: distribution([s["endpoint_ns"] for s in measured
                              if s["operation"] == op])
            for op in operations}
        result["attempts"] = len(measured)
        result["stage_work_ns"] = {}
        for op in operations:
            result["stage_work_ns"][op] = stage_distributions(measured, op)
        result["breaches"] = sum(s["endpoint_ns"] >= LIMIT for s in measured)
        result["over_limit"] = [s for s in measured
                                if s["endpoint_ns"] >= LIMIT]
        result["success"] = all(
            stats["p99"] <= LIMIT for stats in result["operations"].values())
        result["burst_endpoint_ns"] = distribution([
            s["endpoint_ns"] for s in editor.samples
            if s["operation"] == "burst"])
        result["burst_stage_work_ns"] = stage_distributions(
            editor.samples, "burst")
        result["burst_over_limit"] = [s for s in editor.samples
                                      if s["operation"] == "burst" and
                                      s["endpoint_ns"] >= LIMIT]
        result["success"] &= result["burst_endpoint_ns"]["p99"] <= LIMIT
    except BaseException:
        result["error"] = traceback.format_exc()
    finally:
        if editor:
            result["attempts_recorded"] = len(editor.samples)
            result["failed_attempts"] = sum(
                not s["success"] for s in editor.samples)
            result["measured_attempts"] = sum(
                s["measured"] for s in editor.samples)
            try:
                (directory / "final-process.json").write_text(json.dumps(
                    process_state(editor.pid), indent=2))
            except OSError as error:
                result["process_capture_error"] = repr(error)
            editor.close()
        usage = resource.getrusage(resource.RUSAGE_CHILDREN)
        result["child_process_usage"] = {
            name: getattr(usage, name) for name in
            ("ru_utime", "ru_stime", "ru_maxrss", "ru_nvcsw", "ru_nivcsw")}
        publish_result(directory, result)
    return 0 if result["success"] else 1


def stage_distributions(samples, operation):
    result = {}
    for stage in ["syntax.incremental_parse", "syntax.query", "present.frame",
                  "present.handoff", "present.input"]:
        values = [s["stage_work_ns"][stage] for s in samples
                  if s["operation"] == operation and
                  stage in s.get("stage_work_ns", {})]
        result[stage] = {
            "observed": len(values),
            "percentiles": distribution(values) if values else None}
    return result


def publish_result(directory, result):
    temporary = directory / "result.tmp"
    temporary.write_text(json.dumps(result, indent=2))
    temporary.replace(directory / "result.json")


def main():
    if sys.argv[1:] == ["--self-test"]:
        assert distribution(range(1, 101)) == {
            "p50": 50, "p95": 95, "p99": 99, "max": 100}
        assert len(fixture()) == 40 * 1024
        assert fixture().startswith(b"f\n")
        assert source_frame(b"*fixture.rs\r\nfn") == b"fn"
        assert source_frame(b"fn\r\nstatus") == b"fn\r\nstatus"
        assert ANSI.sub(b"", b"\x1b[H\x1b[35mfn\x1b[0m") == b"fn"
        assert stage_distributions([], "insert")["present.input"] == {
            "observed": 0, "percentiles": None}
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
                    return 1
    if len(sys.argv) != 3:
        raise SystemExit(__doc__)
    binary = str(Path(sys.argv[1]).resolve(strict=True))
    mode = os.environ.get("REOVIM_PERF_PROBES", "all")
    assert mode in ("all", "off", "parse", "query", "present"), mode
    directory = Path(sys.argv[2]).resolve()
    directory.mkdir(parents=True, exist_ok=False)
    server = "syntax-perf-" + uuid.uuid4().hex[:12]
    tmux = ["tmux", "-L", server]
    command = shlex.join([sys.executable, str(Path(__file__).resolve()),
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
                raise TimeoutError("collector did not finish in 15 minutes")
            alive = subprocess.run(
                tmux + ["display-message", "-p", "-t", "evidence",
                        "#{pane_dead}"],
                capture_output=True)
            dead = alive.returncode or alive.stdout.strip() == b"1"
            if dead and not (directory / "result.json").exists():
                capture = subprocess.run(
                    tmux + ["capture-pane", "-p", "-S", "-150",
                            "-t", "evidence"],
                    capture_output=True)
                sys.stderr.buffer.write(capture.stdout)
                raise RuntimeError("collector pane died without a result")
            time.sleep(.05)
        result = json.loads((directory / "result.json").read_text())
        capture = subprocess.check_output(
            tmux + ["capture-pane", "-p", "-e", "-t", "evidence"])
        (directory / "tmux.ansi").write_bytes(capture)
        print(json.dumps(result, indent=2))
        return 0 if result["success"] else 1
    finally:
        subprocess.run(tmux + ["kill-server"], capture_output=True)


if __name__ == "__main__":
    sys.exit(main())
