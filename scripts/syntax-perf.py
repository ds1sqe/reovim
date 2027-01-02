#!/usr/bin/env python3
"""Measure a real editor PTY inside tmux; retain every attempt.

Usage: scripts/syntax-perf.py BINARY ARTIFACT-DIR
REOVIM_PERF_BASELINE=1 omits cells for the unchanged-editor baseline.
REOVIM_PERF_FENCED=1 measures typing in a 40 KiB Markdown Rust fence.
REOVIM_PERF_PROBES=all|off|parse|query|present selects detailed probes.
REOVIM_PERF_NUMBERS=1 enables absolute and relative source line numbers.
REOVIM_PERF_WRAP=1 enables wrapping over the existing 40 KiB fixture.
REOVIM_PERF_WINDOWS=4 opens four views of that Buffer in a 2x2 grid.
The workload measures splits, inserts, scrolling, saves and prompt input.
REOVIM_PERF_WORKLOAD=fipe measures 1k-line typing with analysis running.
REOVIM_PERF_WORKLOAD=runtime measures typing during a stepped pure loop.
REOVIM_PERF_FIPE_OBSERVE=1 traces eight pairs (not qualification; 90 s cap).
"""

import errno
from collections import deque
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
    if separator and ANSI.sub(b"", first).rstrip() in (
            b"*fixture.rs", b"*fixture.md", b"*fixture.fipe"):
        return rest
    return frame


def split_fixture(frame):
    rows = ANSI.sub(b"", source_frame(frame)).split(b"\r\n")
    divider = ("─" * 80).encode()
    if divider not in rows:
        return False
    at = rows.index(divider)
    def fixture_top(lines):
        return [text_columns(row) for row in lines[:2]] == [b"f", b"#![no_std]"]
    return fixture_top(rows[:at]) and fixture_top(rows[at + 1:])


def save_written(frame):
    footer = ANSI.sub(b"", frame).rsplit(b"\r\n", 1)[-1].strip()
    return footer.endswith(b"written")


def source_text(frame, numbered):
    lines = ANSI.sub(b"", source_frame(frame)).split(b"\r\n")
    if os.environ.get("REOVIM_PERF_WINDOWS") == "4":
        lines = [line.split("│".encode(), 1)[0].rstrip(b" ") for line in lines]
    plain = b"\r\n".join(text_columns(line) for line in lines)
    if numbered:
        assert re.match(rb"[ 0-9]{4} ", plain), plain[:120]
        return plain[5:]
    return plain


def text_columns(line):
    for cell in ("┃".encode(), "│".encode()):
        if line.endswith(cell):
            return line[:-len(cell)].rstrip(b" ")
    return line


def distribution(samples):
    values = sorted(samples)
    assert values, "no successful observations"
    return {name: values[math.ceil(len(values) * q) - 1]
            for name, q in [("p50", .50), ("p95", .95),
                            ("p99", .99), ("max", 1)]}


def continuation_service(snapshot, sequence):
    prefix = f"present.recent.{sequence}."
    assert all(prefix + field in snapshot
               for field in ("frame_ns", "handoff_ns")), (
        "frame fell out of presentation history", sequence)
    return snapshot[prefix + "frame_ns"] + snapshot[prefix + "handoff_ns"]


def frame_trace(snapshot, sequence):
    prefix = f"present.recent.{sequence}."
    names = ("frame_ns", "handoff_ns", "frame_cpu_ns", "handoff_cpu_ns",
             "tokens_wall_ns", "tokens_cpu_ns", "looks_wall_ns",
             "looks_cpu_ns", "slice_wall_ns", "slice_cpu_ns",
             "observer_wall_ns", "observer_cpu_ns")
    assert all(prefix + name in snapshot for name in names), (
        "frame trace missing or expired", sequence)
    trace = {name: snapshot[prefix + name] for name in names}
    trace["sequence"] = sequence
    trace["rest_wall_ns"] = (trace["frame_ns"] - trace["tokens_wall_ns"]
                             - trace["looks_wall_ns"])
    trace["rest_cpu_ns"] = (trace["frame_cpu_ns"] - trace["tokens_cpu_ns"]
                            - trace["looks_cpu_ns"])
    assert trace["rest_wall_ns"] >= 0 and trace["rest_cpu_ns"] >= 0, trace
    return trace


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
    def __init__(self, binary, directory, baseline, filename="fixture.rs"):
        self.binary, self.directory = binary, directory
        self.filename = filename
        self.baseline = baseline
        self.observe_fipe = os.environ.get("REOVIM_PERF_FIPE_OBSERVE") == "1"
        self.trace = os.environ.get("REOVIM_PERF_FRAME_TRACE") == "1"
        self.pending = b""
        self.frame_arrivals = deque()
        self.received = 0
        self.socket = str(directory / "editor.sock")
        self.raw = (directory / "terminal.ansi").open("wb")
        self.attempts = (directory / "samples.jsonl").open("w")
        self.previous = None
        self.frame_sequence = 0
        self.counter_paths = {}
        self.reader = None
        self.reader_log = None
        self.reader_buffer = b""
        self.samples = []
        self.numbered = False
        mode = os.environ.get("REOVIM_PERF_PROBES", "all")
        self.active = {
            **dict.fromkeys(("syntax.incremental_parse", "syntax.slice",
                             "syntax.forest_job"), mode in ("all", "parse")),
            "syntax.query": mode in ("all", "query"),
            **dict.fromkeys(("present.frame", "present.handoff",
                             "present.input"), mode in ("all", "present")),
        }
        self.step = "cold_open"
        self.signature = None
        self.shape = None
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
                              str(directory / filename)])
        fcntl.ioctl(self.fd, termios.TIOCSWINSZ,
                    struct.pack("HHHH", 24, 80, 0, 0))

    def start(self):
        frame = self.frame()
        self.signature = self.semantic(frame)
        (self.directory / "chrome.json").write_text(json.dumps({
            "bufferline": source_frame(frame) != frame,
            "statusline": ((self.filename.encode() + b"  1:1  r")
                           in ANSI.sub(b"", frame)),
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

        attempt = {"operation": "cold_open"}
        try:
            self.settled_frames(frame, attempt, self.received)
        finally:
            (self.directory / "cold-settlement.json").write_text(
                json.dumps(attempt))

    def observe_phase(self, attempt, phase, sequence=None, counters=None,
                      ready=None):
        if not self.observe_fipe:
            return
        started = time.perf_counter_ns()
        entry = {"phase": phase, "at_ns": started,
                 "sequence": sequence, "pending_bytes": len(self.pending),
                 "ready": bool(ready), "workers": workers(self.pid)}
        if counters is not None:
            entry["emitted"] = counters["present.frame.attempts"]
            entry["syntax_settled"] = counters["syntax.token.settled"]
        entry["observer_ns"] = time.perf_counter_ns() - started
        events = attempt.setdefault("phase_trace", [])
        if len(events) == 128:
            raise RuntimeError("Fipe observation exceeded 128 phase events")
        events.append(entry)

    def before_input(self, attempt, sample_counters=True):
        deadline = time.monotonic() + 5
        while True:
            counters = None
            if sample_counters and not self.baseline:
                self.observe_phase(attempt, "before_input.counter.begin")
                counters = self.counters()
                self.observe_phase(attempt, "before_input.counter.end",
                                   self.frame_sequence, counters)
            recorded = (counters is not None
                        and self.active["present.frame"])
            emitted = (counters["present.frame.attempts"] if recorded
                       else self.frame_sequence)
            quiet = .040 if sample_counters else 0
            ready = self.pending or select.select([self.fd], [], [], quiet)[0]
            self.observe_phase(attempt, "before_input.ready",
                               self.frame_sequence, counters, ready)
            if self.frame_sequence == emitted and not ready:
                return counters
            if time.monotonic() >= deadline:
                raise TimeoutError("frames did not drain before input")
            frame = self.frame(deadline)
            self.signature = self.semantic(frame)
            self.frame_sequence += 1
            prior = {"sequence": self.frame_sequence,
                     "received_ns": self.received}
            if recorded:
                counters = self.counters()
                service = continuation_service(counters, self.frame_sequence)
                prior["service_ns"] = service
                attempt.setdefault(
                    "continuation_service_ns", []).append(service)
                if self.trace:
                    attempt.setdefault("frame_trace", []).append(
                        frame_trace(counters, self.frame_sequence))
            attempt.setdefault("before_input_frames", []).append(prior)

    def frame_times(self, attempt, started):
        arrivals = attempt.setdefault("frame_arrivals_ns",
                                      [self.received - started])
        arrivals.extend(attempt.get("preceding_identical_frames_ns", []))
        arrivals.extend(attempt.get("preceding_background_frames_ns", []))
        arrivals.sort()
        durations = attempt.setdefault("frames_ns", [
            value - (arrivals[i - 1] if i else 0)
            for i, value in enumerate(arrivals)])
        return arrivals, durations

    def settled_frames(self, frame, attempt, started, keyword=None):
        observed = not self.baseline and self.active["syntax.query"]
        presenting = not self.baseline and self.active["present.frame"]
        attempt["settlement_observed"] = observed
        arrivals, durations = self.frame_times(attempt, started)
        last = self.received
        sequence = self.frame_sequence + len(arrivals)
        first = unseen = self.frame_sequence + 1
        services = attempt.setdefault("continuation_service_ns", [])
        saving = attempt["operation"] == "save" and not self.baseline
        deadline = time.monotonic() + (60 if saving else 5)  # As disk-wait.sh.
        probing = not self.baseline and any(self.active.values())
        while True:
            if saving and save_written(frame):
                attempt.setdefault("written_wall_ns", self.received - started)
            written = not saving or "written_wall_ns" in attempt
            self.observe_phase(attempt, "settlement.counter.begin", sequence)
            counters = self.counters() if probing else None
            self.observe_phase(attempt, "settlement.counter.end",
                               sequence, counters)
            if counters is not None:
                attempt.setdefault("frame_snapshots", []).append(counters)
            if presenting and (attempt["operation"] != "cold_open" or self.trace):
                for number in range(unseen, sequence + 1):
                    service = continuation_service(counters, number)
                    attempt.setdefault("frame_services_ns", []).append(service)
                    if number > first:
                        services.append(service)
                    if self.trace:
                        attempt.setdefault("frame_trace", []).append(
                            frame_trace(counters, number))
                unseen = sequence + 1
            settled = not observed or counters["syntax.token.settled"] == 1
            # Off-mode has no settlement observation: silence may be a pause.
            settled &= keyword in (None, fence_keyword(fenced_line(frame)))
            quiet = .002 if observed else .040
            ready = self.pending or select.select([self.fd], [], [], quiet)[0]
            emitted = (counters["present.frame.attempts"]
                       if presenting else sequence)
            self.observe_phase(attempt, "settlement.ready",
                               sequence, counters, ready)
            if settled and written and not ready and sequence == emitted:
                break
            if time.monotonic() >= deadline:
                raise TimeoutError("syntax/save did not settle in time")
            while True:
                frame = self.frame(deadline)
                self.signature = self.semantic(frame)
                arrivals.append(self.received - started)
                durations.append(self.received - last)
                last = self.received
                sequence += 1
                if saving and save_written(frame):
                    attempt.setdefault("written_wall_ns", last - started)
                if END not in self.pending:
                    break
        if presenting:
            self.frame_sequence = sequence
        attempt["settled_wall_ns"] = arrivals[-1]
        if not self.baseline and not probing:
            counters = self.counters()
            attempt["frame_snapshots"] = [counters]
        attempt["continuation_service_observed"] = presenting
        attempt["settle_frames"] = len(arrivals) if observed else None
        attempt["drained_frames"] = len(arrivals)
        if observed:
            attempt["settled_generation"] = counters["syntax.token.generation"]
        return frame, counters

    def semantic(self, frame):
        shapes = re.findall(rb"\x1b\[([26]) q", frame)
        if shapes:
            self.shape = shapes[-1]
        cursors = re.findall(rb"\x1b\[(\d+);(\d+)H", frame)
        assert cursors, "frame lacks final cursor placement"
        return ANSI.sub(b"", frame), cursors[-1], self.shape

    def queue_output(self, chunk, received):
        complete = (self.pending + chunk).count(END) - self.pending.count(END)
        self.pending += chunk
        self.frame_arrivals.extend([received] * complete)
        if len(self.pending) > 2 * 1024 * 1024:
            raise RuntimeError("frame exceeded 2 MiB collector bound")

    def read_output(self):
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
        self.queue_output(chunk, received)

    def frame(self, deadline=None):
        if deadline is None:
            deadline = time.monotonic() + 5
        while END not in self.pending:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError("no complete editor frame within 5 seconds")
            ready, _, _ = select.select([self.fd], [], [], remaining)
            if ready:
                self.read_output()
        frame, self.pending = self.pending.split(END, 1)
        self.received = self.frame_arrivals.popleft()
        return frame + END

    def input_text(self, frame, operation):
        if operation.startswith("runtime_"):
            plain, (row, _), _ = self.signature
            return text_columns(plain.split(b"\r\n")[int(row) - 1]) + b"\r\n"
        return source_text(frame, self.numbered)

    def changed_frame(self, started, attempt, expected=None):
        duplicates = attempt.setdefault("preceding_identical_frames_ns", [])
        background = attempt.setdefault("preceding_background_frames_ns", [])
        deadline = time.monotonic() + 5
        while True:
            frame = self.frame(deadline)
            signature = self.semantic(frame)
            identical = signature == self.signature
            self.signature = signature
            operation = attempt.get("operation", "")
            current = (expected is None or
                       self.input_text(frame, operation).startswith(expected))
            if operation == "open_split":
                current = split_fixture(frame)
            if not identical and current:
                return frame
            prior = duplicates if identical else background
            prior.append(self.received - started)
            expired = time.monotonic() > deadline
            if len(duplicates) + len(background) > 128 or expired:
                raise RuntimeError("no changed frame for input")

    def command(self, *args):
        command = [self.binary, "cli", "--socket", self.socket,
                   "--color=never", *args]
        process = subprocess.Popen(command, stdout=subprocess.PIPE,
                                   stderr=subprocess.PIPE)
        deadline = time.monotonic() + 5
        try:
            while True:
                try:
                    stdout, stderr = process.communicate(timeout=.01)
                    break
                except subprocess.TimeoutExpired as error:
                    if time.monotonic() >= deadline:
                        raise subprocess.TimeoutExpired(
                            command, 5, error.output, error.stderr) from error
                    if select.select([self.fd], [], [], 0)[0]:
                        self.read_output()
        finally:
            if process.poll() is None:
                process.kill()
                process.communicate()
        if process.returncode:
            (self.directory / "observer-error.json").write_text(json.dumps({
                "args": args, "exit": process.returncode,
                "stdout": stdout.decode(errors="replace"),
                "stderr": stderr.decode(errors="replace")}, indent=2))
            raise RuntimeError("observer CLI failed; see observer-error.json")
        return stdout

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
                        "clock_failures", "enabled", "slice", "token",
                        "forest_job"):
                cell = "syntax"
            else:
                assert root in (
                    "frame", "handoff", "input", "same", "quit", "recent"), key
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
            ready, _, _ = select.select(
                [self.reader.stdout, self.fd], [], [], remaining)
            if self.fd in ready:
                self.read_output()
            if self.reader.stdout not in ready:
                continue
            chunk = os.read(self.reader.stdout.fileno(), 4096)
            if not chunk:
                raise RuntimeError("observer EOF; see observer.stderr")
            self.reader_buffer += chunk
            if len(self.reader_buffer) > 65536:
                raise RuntimeError("observer response exceeded 64 KiB")

    def counted(self, delta, stage, expected):
        expected = expected if self.active[stage] else 0
        assert delta[stage + ".attempts"] == expected, (stage, delta)
        assert delta[stage + ".timed"] == expected, (stage, delta)
        assert delta[stage + ".failures"] == 0, (stage, delta)

    def key(self, key, operation="setup", expected=None, measured=False,
            keyword=None):
        self.step = operation if operation != "setup" else f"setup {key!r}"
        attempt = {"operation": operation, "key_hex": key.hex(),
                   "measured": measured, "success": False}
        try:
            runtime = operation.startswith("runtime_")
            diagnostic = runtime or operation.startswith("diagnostic_")
            baseline = self.before_input(attempt, not diagnostic)
            before = self.signature
            observe = (not self.baseline and operation != "setup"
                       and not diagnostic)
            self.previous = baseline if observe else None
            if self.filename == "fixture.fipe" and not runtime:
                attempt["workers_before"] = workers(self.pid)
            started = time.perf_counter_ns()
            attempt["started_ns"] = started
            if os.write(self.fd, key) != len(key):
                raise RuntimeError("partial input write")
            oracle = expected if self.filename == "fixture.fipe" else None
            frame = self.changed_frame(started, attempt, oracle)
            attempt["endpoint_ns"] = self.received - started
            if self.filename == "fixture.fipe" and not runtime:
                attempt["workers_after"] = workers(self.pid)
            if diagnostic:
                arrivals, _ = self.frame_times(attempt, started)
                self.frame_sequence += len(arrivals)
                attempt["drained_frames"] = len(arrivals)
                attempt["settlement_observed"] = False
                attempt["continuation_service_observed"] = False
            else:
                frame, settled_counters = self.settled_frames(
                    frame, attempt, started, keyword)
            plain = self.input_text(frame, operation)
            if expected is not None:
                assert plain.startswith(expected), (expected, plain[:120])
            if operation == "scroll":
                pattern = rb"fixture\.rs\s+(\d+):\d+\s+r\d+"
                old = re.search(pattern, before[0])
                new = re.search(pattern, plain)
                assert old and new, "scroll frame lacks source position"
                assert int(new[1]) == int(old[1]) + 1, (old[0], new[0])
            if observe:
                now = settled_counters
                attempt["counters"] = now
                delta = {k: now[k] - self.previous[k] for k in now
                         if k.endswith(("attempts", "failures", "timed",
                                        "total_ns"))}
                attempt["delta"] = delta
                for stage in (
                        "present.input", "present.frame", "present.handoff"):
                    self.counted(delta, stage, 1 if stage == "present.input"
                                 else attempt["drained_frames"])
                assert all(v == 0 for k, v in delta.items()
                           if k.endswith("failures")), delta
                assert now["syntax.clock_failures"] == 0
                if operation == "scroll":
                    assert delta["syntax.incremental_parse.attempts"] == 0
                if (operation in ("insert", "backspace")
                        and self.active["syntax.query"]):
                    assert now["syntax.token.settled"] == 1
                    assert (now["syntax.token.generation"] >
                            self.previous["syntax.token.generation"])
                if operation.startswith(("minibuffer_", "incsearch_")):
                    assert delta["syntax.incremental_parse.attempts"] == 0
                    assert self.signature[1][0] == b"24", self.signature
                attempt["stages_ns"] = {
                    stage: now[stage + ".last_ns"]
                    for stage in ["syntax.incremental_parse", "syntax.query",
                                  "syntax.slice", "syntax.forest_job",
                                  "present.frame", "present.handoff",
                                  "present.input"]
                    if delta[stage + ".attempts"] == 1 and
                    delta[stage + ".timed"] == 1}
                attempt["stage_work_ns"] = {
                    stage: delta[stage + ".total_ns"]
                    for stage in ["syntax.incremental_parse", "syntax.query",
                                  "syntax.slice", "syntax.forest_job",
                                  "present.frame", "present.handoff",
                                  "present.input"]
                    if delta[stage + ".attempts"] > 0 and
                    delta[stage + ".timed"] == delta[stage + ".attempts"]}
                self.previous = now
            else:
                self.previous = None
            if expected == b"fn":
                assert b"\x1b[1;39mfn\x1b[0m" in source_frame(frame).split(b"\r\n", 1)[0]
            if expected == b"f\r\n":
                assert b"\x1b[1;39m" not in source_frame(frame).split(b"\r\n", 1)[0]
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
        self.step = "burst"
        attempt = {"operation": "burst", "measured": False, "success": False,
                   "key_hex": "6e7f", "frames_ns": []}
        try:
            before = self.before_input(attempt)
            started = time.perf_counter_ns()
            assert os.write(self.fd, b"n\x7f") == 2
            for expected in (b"fn\r\n", b"f\r\n"):
                frame = self.changed_frame(started, attempt, expected)
                attempt["frames_ns"].append(self.received - started)
                assert source_text(frame, self.numbered).startswith(expected), frame[:160]
            attempt["endpoint_ns"] = attempt["frames_ns"][-1]
            attempt["frame_arrivals_ns"] = attempt.pop("frames_ns")
            arrivals = attempt["frame_arrivals_ns"]
            # Sample the two key answers before settlement merges other frames.
            attempt["frames_ns"] = [arrivals[0], arrivals[1] - arrivals[0]]
            self.previous = None
            frame, after = self.settled_frames(frame, attempt, started)
            assert b"\x1b[1;39m" not in source_frame(frame).split(b"\r\n", 1)[0]
            if before is not None:
                delta = {k: after[k] - before[k] for k in after
                         if k.endswith(("attempts", "failures", "timed",
                                        "total_ns"))}
                attempt["counters"], attempt["delta"] = after, delta
                for stage in ("present.frame", "present.handoff",
                              "present.input"):
                    self.counted(delta, stage, 2 if stage == "present.input"
                                 else attempt["drained_frames"])
                assert all(v == 0 for k, v in delta.items()
                           if k.endswith("failures"))
                attempt["stage_work_ns"] = {
                    stage: delta[stage + ".total_ns"]
                    for stage in ("syntax.incremental_parse", "syntax.query",
                                  "syntax.slice", "syntax.forest_job",
                                  "present.frame", "present.handoff",
                                  "present.input")
                    if delta[stage + ".timed"] > 0}
                self.previous = after
            attempt["success"] = True
        except BaseException as error:
            attempt["error"] = repr(error)
            raise
        finally:
            self.attempts.write(json.dumps(attempt) + "\n")
            self.attempts.flush()
            self.samples.append(attempt)


def split_workload(editor, directory):
    for index in range(24):
        for key in b":split":
            editor.key(bytes([key]))
        frame = editor.key(b"\r", "open_split", measured=True)
        assert split_fixture(frame)
        if index == 0:
            (directory / "split.ansi").write_bytes(frame)
        for key in b":q\r":
            frame = editor.key(bytes([key]))
        assert not split_fixture(frame)
        assert source_text(frame, False).startswith(b"f\r\n#![no_std]\r\n")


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


def workers(pid):
    observed = {}
    for task in (Path("/proc") / str(pid) / "task").iterdir():
        try:
            name = (task / "comm").read_text().strip()
        except OSError as error:
            if error.errno in (errno.ENOENT, errno.ESRCH):
                continue
            raise
        if name == "reovim-job":
            observed[task.name] = name
    return observed


def record_environment(binary, directory, original, baseline, counts,
                       numbered, wrapped=False):
    clock_probes = []
    for _ in range(1000):
        start = time.perf_counter_ns()
        clock_probes.append(time.perf_counter_ns() - start)
    environment = {
        "binary": binary, "platform": platform.platform(),
        "python": sys.version,
        "clock": vars(time.get_clock_info("perf_counter")),
        "probe_mode": os.environ.get("REOVIM_PERF_PROBES", "all"),
        "syntax_module": os.environ.get("REOVIM_SYNTAX_MODULE"),
        "syntax_parser_dir": os.environ.get("REOVIM_SYNTAX_PARSER_DIR"),
        "frame_trace": os.environ.get("REOVIM_PERF_FRAME_TRACE") == "1",
        "baseline": baseline, "numbers": numbered, "wrap": wrapped,
        "windows": int(os.environ.get("REOVIM_PERF_WINDOWS", "1")),
        "window_layout": "2x2" if os.environ.get("REOVIM_PERF_WINDOWS") == "4"
                         else "single",
        "clock_pairs_ns": clock_probes,
        "fixture_bytes": len(original), "terminal": "tmux, 80x24, child PTY",
        "endpoint": "before PTY write to complete cursor-show frame received",
        "counts": counts,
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

def finish_editor(editor, directory, result):
    if editor:
        if any(editor.active.values()):
            result["timing"] = "diagnostic only, not a limit reading"
        if "error" in result:
            result["step"] = editor.step
            if editor.signature:
                result["screen"] = editor.signature[0].decode(errors="replace")
        samples = editor.samples
        result["attempts_recorded"] = len(samples)
        result["failed_attempts"] = sum(not s["success"] for s in samples)
        result["measured_attempts"] = sum(s["measured"] for s in samples)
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
    return result_code(result)


def fenced_fixture():
    prefix, suffix = b"```rust\n", b"\n```\n"
    body = fixture()[:40 * 1024 - len(prefix) - len(suffix)]
    return prefix + body + suffix


def fenced_line(frame):
    return b"".join(source_frame(frame).split(b"\r\n")[1:2])


def fence_keyword(line):
    return re.search(rb"\x1b\[(?:[1-9];)*1;39(?:;\d+)*mfn", line) is not None


def fenced_pane(binary, directory):
    assert os.environ.get("REOVIM_PERF_BASELINE") != "1"
    original = fenced_fixture()
    (directory / "fixture.md").write_bytes(original)
    record_environment(binary, directory, original, False, {
        "insert_pairs": 200, "warmup_pairs": 10, "workload": "fenced_typing",
    }, False)
    editor, result = None, {"success": False, "workload": "fenced_typing"}
    try:
        editor = Editor(binary, directory, False, "fixture.md")
        editor.start()
        for key in b"j", b"A": editor.key(key)
        for index in range(210):
            time.sleep(.001 + (index % 5) * .001)
            for key, operation, text in (
                    (b"n", "insert", b"fn"), (b"\x7f", "backspace", b"f")):
                frame = editor.key(key, operation, measured=index >= 10,
                                   keyword=text == b"fn")
                line = fenced_line(frame)
                assert text_columns(ANSI.sub(b"", line)).strip() == text, line
                if index == 10:
                    (directory / (operation + ".ansi")).write_bytes(frame)
        editor.key(b"\x1b")
        visible = editor.command("cat", "/session/1/client/1/self/dev/buffers/0")
        (directory / "buffer-after.md").write_bytes(visible)
        assert visible == original, "paired typing changed Buffer bytes"
        assert (directory / "fixture.md").read_bytes() == original
        measured = [sample for sample in editor.samples if sample["measured"]]
        operations = ("insert", "backspace")
        result["operations"] = endpoints(measured, operations)
        result["stage_work_ns"] = {
            operation: stage_distributions(measured, operation)
            for operation in operations}
        gated = [sample for sample in editor.samples
                 if sample["operation"] in operations]
        services = [value for sample in editor.samples
                    for value in sample["continuation_service_ns"]]
        result["attempts"] = len(measured)
        result["settled_wall_ns"] = distribution([
            sample["settled_wall_ns"] for sample in measured])
        result["breaches"] = sum(sample["endpoint_ns"] > LIMIT
                                 for sample in gated)
        result["over_limit"] = [sample for sample in gated
                                if sample["endpoint_ns"] > LIMIT]
        result["continuation_service_ns"] = (
            distribution(services) if services else None)
        result["continuation_service_breaches"] = sum(
            value > LIMIT for value in services)
        result["success"] = (not result["breaches"]
                             and not result["continuation_service_breaches"])
    except BaseException:
        result["error"] = traceback.format_exc()
    return finish_editor(editor, directory, result)


def pane(binary, directory):
    if os.environ.get("REOVIM_PERF_WORKLOAD") == "runtime":
        return runtime_pane(binary, directory)
    if os.environ.get("REOVIM_PERF_WORKLOAD") == "fipe":
        return fipe_pane(binary, directory)
    baseline = os.environ.get("REOVIM_PERF_BASELINE") == "1"
    numbered = os.environ.get("REOVIM_PERF_NUMBERS") == "1"
    wrapped = os.environ.get("REOVIM_PERF_WRAP") == "1"
    original = fixture()
    (directory / "fixture.rs").write_bytes(original)
    record_environment(binary, directory, original, baseline, {
        "open_split": 0 if baseline else 24,
        "insert_pairs": 200, "scroll": 200, "save": 100,
        "burst_pairs": 100, "idle_seconds": .25,
        "minibuffer_pairs": 0 if baseline else 200,
        "incsearch_pairs": 0 if baseline else 200,
    }, numbered, wrapped)
    editor = None
    result = {"success": False}
    try:
        editor = Editor(binary, directory, baseline)
        editor.start()
        if not baseline:
            split_workload(editor, directory)
        if os.environ.get("REOVIM_PERF_WINDOWS") == "4":
            for keys in (b"\x17v", b"\x17s", b"\x17l", b"\x17s"):
                window_frame = editor.key(keys)
            path = "/session/1/client/1/self/dev/windows"
            windows = editor.command("ls", path)
            (directory / "windows.txt").write_bytes(windows)
            assert windows.decode().split() == ["0", "1", "2", "3"], windows
            assert "│".encode() in window_frame
            assert "─".encode() in window_frame
            (directory / "four-windows.ansi").write_bytes(window_frame)
            capture = subprocess.check_output([
                "tmux", "capture-pane", "-p", "-e", "-t",
                os.environ["TMUX_PANE"]])
            (directory / "four-windows.tmux.ansi").write_bytes(capture)
        if wrapped:
            for key in b":set wrap\r":
                wrap_frame = editor.key(bytes([key]))
            path = "/session/1/client/1/self/vim/options/wrap"
            assert editor.command("cat", path) == b"1\n"
            (directory / "wrap-on.ansi").write_bytes(wrap_frame)
            capture = subprocess.check_output([
                "tmux", "capture-pane", "-p", "-e", "-t",
                os.environ["TMUX_PANE"]])
            (directory / "wrap-on.tmux.ansi").write_bytes(capture)
        if numbered:
            for key in b":set number relativenumber\r":
                numbered_frame = editor.key(bytes([key]))
            editor.numbered = True
            assert source_text(numbered_frame, True).startswith(b"f\r\n")
            for name in ("number", "relativenumber"):
                path = f"/session/1/client/1/self/vim/options/{name}"
                assert editor.command("cat", path) == b"1\n"
            (directory / "numbers-on.ansi").write_bytes(numbered_frame)
            capture = subprocess.check_output([
                "tmux", "capture-pane", "-p", "-e", "-t",
                os.environ["TMUX_PANE"]])
            (directory / "numbers-on.tmux.ansi").write_bytes(capture)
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
            operations.append("open_split")
            minibuffer_workload(editor, directory)
            operations += ["minibuffer_insert", "minibuffer_backspace",
                           "incsearch_insert", "incsearch_backspace"]
        measured = [s for s in editor.samples if s["measured"]]
        result["operations"] = endpoints(measured, operations)
        result["save_written_ns"] = distribution([
            sample["written_wall_ns"] for sample in measured
            if sample["operation"] == "save" and "written_wall_ns" in sample
        ]) if not baseline else None
        result["attempts"] = len(measured)
        result["stage_work_ns"] = {op: stage_distributions(measured, op)
                                   for op in operations}
        bursts = [sample for sample in editor.samples
                  if sample["operation"] == "burst"]
        gated = [s for s in editor.samples
                 if s["operation"] in operations]
        services = [value for sample in editor.samples
                    for value in sample["continuation_service_ns"]]
        result["settlement_observed"] = (
            not baseline and editor.active["syntax.query"])
        result["continuation_service_observed"] = (
            not baseline and editor.active["present.frame"])
        result["continuation_service_ns"] = (
            distribution(services) if services else None)
        result["continuation_service_breaches"] = (
            sum(value > LIMIT for value in services))
        result["settled_wall_ns"] = (
            distribution([s["settled_wall_ns"] for s in measured]))
        gaps = [gap for sample in measured for gap in sample["frames_ns"][1:]]
        result["continuation_arrival_gaps_ns"] = (
            distribution(gaps) if gaps else None)
        result["breaches"] = sum(s["endpoint_ns"] > LIMIT for s in gated)
        result["over_limit"] = [s for s in gated if s["endpoint_ns"] > LIMIT]
        result["burst_endpoint_ns"] = (
            distribution([s["endpoint_ns"] for s in bursts]))
        result["burst_stage_work_ns"] = (
            stage_distributions(editor.samples, "burst"))
        result["burst_over_limit"] = [
            s for s in bursts if any(v > LIMIT for v in s["frames_ns"][:2])]
        result["success"] = (not result["breaches"]
                             and not result["burst_over_limit"]
                             and all(value <= LIMIT for value in services))
    except BaseException:
        result["error"] = traceback.format_exc()
    return finish_editor(editor, directory, result)


def fipe_pane(binary, directory):
    original = b"# typing\n" + b"".join(
        f"value{i} = {i} + 1\n".encode() for i in range(999))
    (directory / "fixture.fipe").write_bytes(original)
    observing = os.environ.get("REOVIM_PERF_FIPE_OBSERVE") == "1"
    pairs, warmup = (8, 0) if observing else (100, 10)
    record_environment(binary, directory, original, False, {
        "typing_pairs": pairs, "warmup_pairs": warmup,
        "lines": 1000, "burst_pause_seconds": .18}, False)
    result = {"success": False}
    editor = None
    try:
        editor = Editor(binary, directory, False, "fixture.fipe")
        editor.start()
        editor.key(b"A")
        before = editor.counters()
        for index in range(pairs + warmup):
            if index % 5 == 0:
                time.sleep(.18)
            frame = editor.key(b"x", "diagnostic_insert", b"# typingx",
                               measured=index >= warmup)
            if index == warmup:
                (directory / "typing.ansi").write_bytes(frame)
            editor.key(b"\x7f", "diagnostic_backspace", b"# typing\r\n",
                       measured=index >= warmup)
        measured = [sample for sample in editor.samples if sample["measured"]]
        overlap = [sample for sample in measured if
                   set(sample.get("workers_before", {})) &
                   set(sample.get("workers_after", {}))]
        result["endpoint_ns"] = distribution([
            sample["endpoint_ns"] for sample in measured])
        result["qualification"] = (not observing and
                                   not any(editor.active.values()))
        result["worker_overlap_samples"] = len(overlap)
        result["worker_overlap_endpoint_ns"] = distribution([
            sample["endpoint_ns"] for sample in overlap]) if overlap else None
        result["operations"] = endpoints(
            measured, ("diagnostic_insert", "diagnostic_backspace"))
        result["over_limit"] = [sample for sample in measured
                                if sample["endpoint_ns"] > LIMIT]
        result["stage_work_ns"] = {
            op: stage_distributions(measured, op)
            for op in result["operations"]}
        editor.key(b"\x1b")
        after = editor.counters()
        delta = {key: after[key] - before[key] for key in after
                 if key.endswith(("attempts", "failures", "timed", "total_ns"))}
        editor.counted(delta, "present.input", 2 * (pairs + warmup) + 1)
        assert all(value == 0 for key, value in delta.items()
                   if key.endswith("failures")), delta
        assert after["syntax.clock_failures"] == 0
        result["counter_sampling"] = "workload boundaries; includes exit key"
        result["aggregate_counters"] = {
            "before": before, "after": after, "delta": delta}
        buffer = "/session/1/client/1/self/dev/buffers/0"
        assert editor.command("cat", buffer) == original
        result["success"] = (
            len(overlap) >= 100 and result["endpoint_ns"]["p99"] < LIMIT
            and result["worker_overlap_endpoint_ns"]["p99"] < LIMIT
            and all(values["p99"] < LIMIT
                    for values in result["operations"].values()))
        if observing:
            # Completing this bounded observation is not qualification.
            result["success"] = True
    except BaseException:
        result["error"] = traceback.format_exc()
    return finish_editor(editor, directory, result)


def execution_state(answer):
    record = re.fullmatch(rb'State "([a-z]+)" ([0-9]+)\s*', answer)
    assert record, answer
    return {"phase": record[1].decode(), "steps": int(record[2])}


def runtime_pane(binary, directory):
    original = (b"loop: I64 -> I64 = n => loop (n + 1)\nloop 0\n# %%\n"
                b"# typing\n# %%\n6 * 7\n# %%\nuse text.open\n"
                b"text.open.new (text.open.at /module/text/open)\n"
                b'"host complete"\n')
    (directory / "fixture.fipe").write_bytes(original)
    record_environment(binary, directory, original, False, {
        "typing_pairs": 100, "warmup_pairs": 10,
        "workload": "stepped_pure_loop", "burst_pause_seconds": .005}, False)
    result = {"success": False, "workload": "stepped_pure_loop"}
    editor = None
    node = "/session/1/client/1/self/notebook/0"
    observer = node + "/execution"
    prefix = f"use client.notebook\nn = notebook.at {node}\n"

    def cli(label, source):
        (directory / (label + ".fipe")).write_text(source)
        editor.step = label
        answer = editor.command("-c", source)
        (directory / (label + ".out")).write_bytes(answer)
        return answer

    def output(label, cell):
        cli(label, prefix + f"notebook.start n {cell}")
        wait_phase(label + "-state", "done")
        return cli(label + "-output", "use client.looks\n"
                   f"rows = looks.lines (looks.at {node}/looks) 0 1000 "
                   "(resource /session/1/client/1/self/dev/windows/0)\n"
                   "map (v => (v.placement, v.text, v.style)) rows")

    def wait_phase(label, phase):
        deadline = time.monotonic() + 5
        while state(label)["phase"] != phase:
            if time.monotonic() >= deadline:
                raise TimeoutError(f"{label} did not reach {phase}")

    def state(label):
        answer = cli(label, "use client.execution\nexecution.state "
                     f"(execution.at {observer})")
        observed = execution_state(answer)
        observed["at_ns"] = time.perf_counter_ns()
        return observed

    try:
        editor = Editor(binary, directory, False, "fixture.fipe")
        editor.start()
        cli("budget", '"1000000000000" | put '
            '/session/1/client/1/self/fipe/budget')
        cli("start", prefix + "notebook.start n 0")
        before = state("before")
        assert before["phase"] == "running", before
        identity = editor.command("stat", observer)
        (directory / "execution-before.stat").write_bytes(identity)
        editor.key(b"3j$")
        editor.key(b"A")
        for index in range(110):
            if index % 5 == 0:
                time.sleep(.005)
            frame = editor.key(b"x", "runtime_insert", b"# typingx\r\n",
                               measured=index >= 10)
            if index == 10:
                (directory / "running-typing.ansi").write_bytes(frame)
            editor.key(b"\x7f", "runtime_backspace", b"# typing\r\n",
                       measured=index >= 10)
        after = state("after")
        final_identity = editor.command("stat", observer)
        (directory / "execution-after.stat").write_bytes(final_identity)
        assert identity == final_identity
        assert before["phase"] == after["phase"] == "running"
        assert after["steps"] > before["steps"] > 0
        measured = [s for s in editor.samples if s["measured"]]
        assert len(measured) == 200
        assert all(before["at_ns"] < s["started_ns"] < after["at_ns"]
                   for s in measured)
        result["vm_activity"] = {"before": before, "after": after,
            "same_execution": True, "covered_samples": len(measured),
            "policy": "same retained Running execution brackets all input; "
                      "strictly advancing VM stops across the interval"}
        result["endpoint_ns"] = distribution([s["endpoint_ns"] for s in measured])
        result["operations"] = endpoints(
            measured, ("runtime_insert", "runtime_backspace"))
        interrupted = editor.key(b"\x03")
        (directory / "interrupted.ansi").write_bytes(interrupted)
        wait_phase("interrupt", "interrupted")
        editor.key(b"\x1b")
        lines = output("next", 2)
        assert b'"42"' in lines, lines
        host = output("host", 3)
        assert b'(0, "host complete", 4)' in host, host
        cli("cli-cancel-start", prefix + "notebook.start n 0")
        cli("cli-cancel", "use client.execution\nexecution.interrupt "
            f"(execution.at {observer})")
        wait_phase("cli-cancel-state", "interrupted")
        result["journey"] = {"typed_interrupt": True, "next_cell": 42,
                             "host_requests": True,
                             "cli_start_poll_interrupt": True}
        buffer = "/session/1/client/1/self/dev/buffers/0"
        assert editor.command("cat", buffer) == original
        result["success"] = (result["endpoint_ns"]["p99"] < LIMIT
            and all(v["p99"] < LIMIT for v in result["operations"].values()))
    except BaseException:
        result["error"] = traceback.format_exc()
    return finish_editor(editor, directory, result)


def endpoints(samples, operations):
    return {op: distribution([s["endpoint_ns"] for s in samples
                              if s["operation"] == op]) for op in operations}


def stage_distributions(samples, operation):
    result = {}
    for stage in ["syntax.incremental_parse", "syntax.query", "syntax.slice",
                  "syntax.forest_job", "present.frame", "present.handoff",
                  "present.input"]:
        values = [s["stage_work_ns"][stage] for s in samples
                  if s["operation"] == operation and
                  stage in s.get("stage_work_ns", {})]
        result[stage] = {
            "observed": len(values),
            "percentiles": distribution(values) if values else None}
    return result


def result_code(result):
    if "error" in result:
        return 2
    return 0 if result["success"] else 1


def publish_result(directory, result):
    temporary = directory / "result.tmp"
    temporary.write_text(json.dumps(result, indent=2))
    temporary.replace(directory / "result.json")


def main():
    if sys.argv[1:] == ["--self-test"]:
        from unittest import TestCase
        raises = TestCase().assertRaises
        assert result_code({"success": True}) == 0
        assert result_code({"success": False}) == 1
        assert result_code({"success": False, "error": "timeout"}) == 2
        assert execution_state(b'State "running" 123\n') == {
            "phase": "running", "steps": 123}
        with raises(AssertionError):
            execution_state(b'State "running" -1\n')
        from unittest.mock import patch
        tasks = [Path("/proc/7/task") / str(i) for i in range(1, 5)]
        vanished = [ProcessLookupError(errno.ESRCH, "task exited"),
                    OSError(errno.ENOENT, "task vanished")]
        with patch.object(Path, "iterdir", return_value=iter(tasks)):
            with patch.object(Path, "read_text", side_effect=[
                    *vanished, "reovim-job\n", "main\n"]):
                assert workers(7) == {"3": "reovim-job"}
        with patch.object(Path, "iterdir", return_value=iter(tasks)):
            with patch.object(Path, "read_text", side_effect=PermissionError(
                    errno.EACCES, "task is not readable")):
                with raises(PermissionError):
                    workers(7)
        top = b"f\r\n#![no_std]\r\n"
        divider = ("─" * 80 + "\r\n").encode()
        assert split_fixture(top + divider + top)
        assert not split_fixture(top + divider + b"another buffer")
        assert not split_fixture(b"another buffer\r\n" + divider + top)
        assert not split_fixture(top + top)
        assert save_written(b"body\r\nwritten" + END)
        assert not save_written(b"written\r\nwriting" + END)
        assert distribution(range(1, 101)) == {
            "p50": 50, "p95": 95, "p99": 99, "max": 100}
        assert len(fixture()) == 40 * 1024
        assert fixture().startswith(b"f\n")
        assert source_frame(b"*fixture.rs\r\nfn") == b"fn"
        assert source_frame(b"*fixture.md\r\nrust\r\nf") == b"rust\r\nf"
        assert len(fenced_fixture()) == 40 * 1024
        assert fenced_fixture().startswith(b"```rust\nf\n")
        assert fenced_fixture().endswith(b"\n```\n")
        assert fence_keyword(b"\x1b[1;39;48;5;236mfn\x1b[0m")
        assert source_frame(b"*fixture.rs   \r\nbody") == b"body"
        assert not fence_keyword(b"\x1b[36;48;5;35mf\x1b[0m")
        assert source_frame(b"*fixture.fipe\r\nvalue") == b"value"
        assert source_frame(b"fn\r\nstatus") == b"fn\r\nstatus"
        assert source_text(b"\x1b[33m   1 \x1b[0mfn\r\n", True) == b"fn\r\n"
        assert source_text(b"fn\r\n", False) == b"fn\r\n"
        row = "f    ┃\r\nleft│right    │\r\n".encode()
        assert source_text(row, False) == "f\r\nleft│right\r\n".encode()
        with patch.dict(os.environ, {"REOVIM_PERF_WINDOWS": "4"}):
            row = "fn    │fn    \r\nf     │f     \r\n".encode()
            assert source_text(row, False) == b"fn\r\nf\r\n"
            row = "fn   ┃│fn   ┃\r\nf    ││f    │\r\n".encode()
            assert source_text(row, False) == b"fn\r\nf\r\n"
        assert ANSI.sub(b"", b"\x1b[H\x1b[1;39mfn\x1b[0m") == b"fn"
        assert stage_distributions([], "insert")["present.input"] == {
            "observed": 0, "percentiles": None}
        queued = Editor.__new__(Editor)
        queued.pending, queued.frame_arrivals = b"", deque()
        queued.queue_output(b"one" + END + b"tw", 100)
        queued.queue_output(b"o" + END + b"three" + END, 200)
        assert queued.frame() == b"one" + END and queued.received == 100
        assert queued.frame() == b"two" + END and queued.received == 200
        assert queued.frame() == b"three" + END and queued.received == 200
        assert not queued.pending and not queued.frame_arrivals
        decoder = Editor.__new__(Editor)
        decoder.shape = None
        first = decoder.semantic(b"\x1b[Hfn\x1b[1;2H\x1b[6 q" + END)
        assert first == decoder.semantic(b"\x1b[Hfn\x1b[1;2H" + END)
        assert first != decoder.semantic(b"\x1b[Hfn\x1b[1;3H" + END)
        endpoint = Editor.__new__(Editor)
        endpoint.pending, endpoint.frame_arrivals = b"", deque()
        endpoint.shape, endpoint.numbered = None, False
        endpoint.signature = endpoint.semantic(b"\x1b[Hold\x1b[1;1H" + END)
        background = b"\x1b[Hold\x1b[1;2H" + END
        typed_frame = b"\x1b[Hnew\x1b[1;4H" + END
        endpoint.queue_output(background, 100)
        endpoint.queue_output(typed_frame, 200)
        attempt = {}
        assert endpoint.changed_frame(0, attempt, b"new") == typed_frame
        assert endpoint.received == 200
        endpoint.signature = (b"busy\r\n# typingx\r\n", (b"2", b"10"), None)
        assert endpoint.input_text(b"", "runtime_insert") == b"# typingx\r\n"
        assert attempt["preceding_background_frames_ns"] == [100]
        history = {"present.recent.3.frame_ns": 7,
                   "present.recent.3.handoff_ns": 11}
        assert continuation_service(history, 3) == 18
        with raises(AssertionError):
            continuation_service(history, 2)
        trace_values = {
            "frame_ns": 100, "handoff_ns": 4, "frame_cpu_ns": 60,
            "handoff_cpu_ns": 2, "tokens_wall_ns": 30, "tokens_cpu_ns": 20,
            "looks_wall_ns": 19, "looks_cpu_ns": 7, "slice_wall_ns": 25,
            "slice_cpu_ns": 22, "observer_wall_ns": 5, "observer_cpu_ns": 3,
        }
        traced = {"present.recent.3." + k: v for k, v in trace_values.items()}
        attribution = frame_trace(traced, 3)
        assert attribution["rest_wall_ns"] == 51
        assert attribution["rest_cpu_ns"] == 33
        with raises(AssertionError):
            frame_trace(history, 3)
        observer = Editor.__new__(Editor)
        observer.baseline = False
        observer.observe_fipe = True
        observer.pid = os.getpid()
        observer.pending = b""
        phase = {}
        observer.observe_phase(phase, "test")
        assert phase["phase_trace"][0]["phase"] == "test"
        assert phase["phase_trace"][0]["observer_ns"] >= 0
        observer.observe_fipe = False
        observer.trace = False
        observer.active = {"syntax.query": True, "present.frame": True}
        observer.frame_sequence, observer.received = 0, 100
        observer.pending, observer.shape, observer.fd = b"", None, -1
        snapshot = {"present.frame.attempts": 2, "syntax.token.settled": 1,
                    "syntax.token.generation": 7,
                    "present.recent.1.frame_ns": 7,
                    "present.recent.1.handoff_ns": 11,
                    "present.recent.2.frame_ns": 13,
                    "present.recent.2.handoff_ns": 17}
        observer.counters = lambda: snapshot
        def next_frame(deadline):
            assert deadline is not None
            observer.received += 100
            return b"\x1b[Hfn\x1b[1;2H" + END
        observer.frame = next_frame
        original_select = select.select
        select.select = lambda *_: ([], [], [])
        try:
            attempt = {"operation": "insert"}
            observer.settled_frames(b"", attempt, 0)
            assert observer.frame_sequence == 2
            assert attempt["frame_services_ns"] == [18, 30]
            assert attempt["continuation_service_ns"] == [30]
            observer.frame_sequence, observer.received = 0, 100
            observer.pending, observer.frame_arrivals = b"", deque()
            del observer.frame
            observer.queue_output(
                b"\x1b[Hone\x1b[1;1H" + END
                + b"\x1b[Htwo\x1b[1;2H" + END, 200)
            snapshot["present.frame.attempts"] = 3
            snapshot["present.recent.3.frame_ns"] = 19
            snapshot["present.recent.3.handoff_ns"] = 23
            reads = []
            def batched_counters():
                reads.append(True)
                return snapshot
            observer.counters = batched_counters
            batched = {"operation": "insert"}
            observer.settled_frames(b"", batched, 0)
            assert len(reads) == 2
            assert batched["frame_arrivals_ns"] == [100, 200, 200]
            assert batched["frame_services_ns"] == [18, 30, 42]
            assert batched["continuation_service_ns"] == [30, 42]
            observer.frame_sequence, observer.received = 0, 300
            preceding = {"operation": "insert",
                         "preceding_background_frames_ns": [100],
                         "preceding_identical_frames_ns": [200]}
            observer.settled_frames(b"", preceding, 0)
            assert preceding["frame_arrivals_ns"] == [100, 200, 300]
            assert preceding["frame_services_ns"] == [18, 30, 42]
            from io import StringIO
            observer.frame_sequence, observer.numbered = 0, False
            cursor = b"\x1b[1;2H" + END
            observer.signature = observer.semantic(b"f\r\nwritten" + cursor)
            observer.queue_output(b"f\r\nINSERT" + cursor, 1100)
            observer.queue_output(b"fn\r\nINSERT" + cursor, 1300)
            observer.queue_output(b"f\r\nINSERT" + cursor, 1600)
            observer.attempts, observer.samples = StringIO(), []
            with (patch.object(observer, "before_input", return_value=None),
                  patch.object(time, "perf_counter_ns", return_value=1000),
                  patch.object(os, "write", return_value=2)):
                observer.burst()
            burst = observer.samples[-1]
            assert burst["preceding_background_frames_ns"] == [100]
            assert burst["frames_ns"] == [300, 300]
            assert burst["endpoint_ns"] == 600
            assert burst["frame_arrivals_ns"] == [100, 300, 600]
            assert burst["frame_services_ns"] == [18, 30, 42]
            assert burst["drained_frames"] == observer.frame_sequence == 3
            snapshot["present.frame.attempts"] = 2
            observer.counters = lambda: snapshot
            observer.frame = next_frame
            observer.frame_sequence = 0
            queued = {}
            assert observer.before_input(queued) is snapshot
            assert ([f["sequence"] for f in queued["before_input_frames"]]
                    == [1, 2])
            assert queued["continuation_service_ns"] == [18, 30]
            def forbidden_counter():
                raise AssertionError("counter read before timed frame")
            observer.counters = forbidden_counter
            observer.frame_sequence = 0
            observer.pending, observer.frame_arrivals = b"", deque()
            del observer.frame
            observer.queue_output(b"\x1b[Hready\x1b[1;1H" + END, 500)
            waits = []
            def immediate_select(*args):
                waits.append(args[-1])
                return [], [], []
            select.select = immediate_select
            drained = {}
            assert observer.before_input(drained, False) is None
            assert observer.signature[0] == b"ready"
            assert waits and all(wait == 0 for wait in waits)
            assert not observer.pending and not observer.frame_arrivals
            observer.active = {"syntax.query": False, "present.frame": False}
            def quiet(*args):
                observer.counters = lambda: snapshot
                return [], [], []
            select.select = quiet
            for op, frame in (("insert", b"fn"), ("save", b"written")):
                observer.counters = forbidden_counter
                observer.received = 100
                observer.queue_output(frame + cursor, 200)
                attempt = {"operation": op, "endpoint_ns": 100}
                _, after = observer.settled_frames(b"first", attempt, 0)
                assert after is snapshot and attempt["settled_wall_ns"] == 200
                assert attempt["endpoint_ns"] == 100
                if op == "save":
                    assert attempt["written_wall_ns"] == 200
        finally:
            select.select = original_select
        assert len(calibration()) == 1000
        return 0
    if len(sys.argv) == 4 and sys.argv[1] == "--pane":
        directory = Path(sys.argv[3])
        with (directory / "collector.log").open("w") as log:
            with contextlib.redirect_stderr(log):
                try:
                    run = (fenced_pane if os.environ.get("REOVIM_PERF_FENCED")
                           == "1" else pane)
                    return run(sys.argv[2], directory)
                except BaseException:
                    publish_result(directory, {
                        "success": False, "error": traceback.format_exc()})
                    return 2
    if len(sys.argv) != 3:
        raise SystemExit(__doc__)
    binary = str(Path(sys.argv[1]).resolve(strict=True))
    windows = os.environ.get("REOVIM_PERF_WINDOWS", "1")
    assert windows in ("1", "4"), windows
    mode = os.environ.get("REOVIM_PERF_PROBES", "all")
    assert mode in ("all", "off", "parse", "query", "present"), mode
    if os.environ.get("REOVIM_PERF_FRAME_TRACE") == "1":
        assert mode == "all", "frame trace requires all probes"
        assert os.environ.get("REOVIM_PERF_FENCED") == "1", (
            "frame trace selects the Markdown looks provider")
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
        observing = os.environ.get("REOVIM_PERF_FIPE_OBSERVE") == "1"
        limit = 90 if observing else 1800
        deadline = time.monotonic() + limit
        while not (directory / "result.json").exists():
            if time.monotonic() > deadline:
                raise TimeoutError("collector exceeded its run deadline")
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
        return result_code(result)
    finally:
        subprocess.run(tmux + ["kill-server"], capture_output=True)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except Exception:
        traceback.print_exc()
        sys.exit(2)
