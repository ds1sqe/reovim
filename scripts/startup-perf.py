#!/usr/bin/env python3
"""Counterbalanced whole startups: pristine, instrumented-off, instrumented-on.

Usage: startup-perf.py BINARY ARTIFACT-DIR --pristine BASE-BINARY
The lead runs 50 starts per variant on quiet home. --development runs one
functional off/on cycle locally and makes no performance claim. Every attempt
is retained. Linux CLOCK_MONOTONIC is shared with the child's startup capture.
"""

import argparse
import errno
import fcntl
import hashlib
import json
import math
import mmap
import os
from pathlib import Path
import platform
import pty
import re
import select
import signal
import struct
import subprocess
import sys
import termios
import time
import traceback
import tty

ROOT = Path(__file__).resolve().parent.parent
END = b"\x1b[?25h"
ANSI = re.compile(rb"\x1b\[[0-?]*[ -/]*[@-~]")
FIXTURE = b"one\ntwo\n"
LIMIT = 50_000_000


def distribution(values):
    ordered = sorted(values)
    return {name: ordered[min(len(ordered) - 1,
                             math.ceil(fraction * len(ordered)) - 1)]
            for name, fraction in (("p50", .5), ("p95", .95),
                                   ("p99", .99), ("max", 1))}


def parse_capture(raw):
    lines = raw.decode("ascii").splitlines()
    assert lines[0] == "startup 1 complete", lines[0]
    result = {"spans": []}
    for line in lines[1:]:
        fields = line.split()
        if fields[0] == "observer":
            result["observer_body_ns"] = list(map(int, fields[1:]))
        elif fields[0] == "retained_bytes":
            result["retained_bytes"] = int(fields[1])
        else:
            assert len(fields) == 8 and fields[0] == "span", line
            ident, parent = map(int, fields[1:3])
            start, cpu_start, end, cpu_end = map(int, fields[4:])
            assert ident == len(result["spans"]) + 1 and 0 <= parent < ident
            assert start <= end and cpu_start <= cpu_end
            result["spans"].append({"id": ident, "parent": parent,
                "phase": fields[3], "start_ns": start, "end_ns": end,
                "cpu_start_ns": cpu_start, "cpu_end_ns": cpu_end,
                "wall_ns": end - start, "cpu_ns": cpu_end - cpu_start})
    spans = result["spans"]
    assert spans and spans[0]["phase"] == "main" and len(spans) <= 128
    for span in spans:
        children = [s for s in spans if s["parent"] == span["id"]]
        for child in children:
            assert span["start_ns"] <= child["start_ns"]
            assert child["end_ns"] <= span["end_ns"]
        span["exclusive_wall_ns"] = span["wall_ns"] - sum(
            s["wall_ns"] for s in children)
        span["exclusive_cpu_ns"] = span["cpu_ns"] - sum(
            s["cpu_ns"] for s in children)
        assert span["exclusive_wall_ns"] >= 0
        assert span["exclusive_cpu_ns"] >= 0
    return result


def receive(fd, chunks, deadline):
    remaining = deadline - time.monotonic()
    assert remaining > 0, "startup timed out"
    if not select.select([fd], [], [], remaining)[0]:
        raise TimeoutError("startup produced no complete frame")
    try:
        chunk = os.read(fd, 65536)
    except OSError as error:
        if error.errno == errno.EIO:
            raise RuntimeError("editor exited before a frame") from error
        raise
    arrived = time.monotonic_ns()
    assert chunk, "editor EOF"
    chunks.append(chunk)
    assert sum(map(len, chunks)) <= 1_048_576, "terminal capture overflow"
    return arrived


def snapshot(binary, socket, fd, chunks, directory):
    env = os.environ.copy()
    env.pop("REOVIM_STARTUP_TRACE", None)
    process = subprocess.Popen([binary, "cli", "--socket", socket,
        "--color=never", "cat", "/session/1/client/1/self/startup"],
        stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=env)
    deadline = time.monotonic() + 5
    try:
        while True:
            try:
                out, errors = process.communicate(timeout=.01)
                break
            except subprocess.TimeoutExpired:
                assert time.monotonic() < deadline, "snapshot timed out"
                if select.select([fd], [], [], 0)[0]:
                    receive(fd, chunks, deadline)
        (directory / "snapshot.stderr").write_bytes(errors)
        (directory / "snapshot.txt").write_bytes(out)
        assert process.returncode == 0, errors
        return parse_capture(out)
    finally:
        if process.poll() is None:
            process.kill()
            process.communicate()


def stop(pid, fd, chunks, inserting=False):
    os.write(fd, (b"\x1b[27u" if inserting else b"") + b":q!\r")
    deadline = time.monotonic() + 3
    while time.monotonic() < deadline:
        ended, status = os.waitpid(pid, os.WNOHANG)
        if ended:
            return os.waitstatus_to_exitcode(status)
        if select.select([fd], [], [], .01)[0]:
            try:
                chunk = os.read(fd, 65536)
                if chunk:
                    chunks.append(chunk)
            except OSError:
                pass
    raise TimeoutError("editor did not quit")


def attempt(binary, variant, directory, early_key=False):
    directory.mkdir()
    (directory / "startup.txt").write_bytes(FIXTURE)
    env = os.environ.copy()
    env.update(TERM="xterm-256color", XDG_CONFIG_HOME=str(directory / "config"),
               XDG_RUNTIME_DIR=str(directory / "run"))
    env.pop("NO_COLOR", None)
    env.pop("REOVIM_STARTUP_TRACE", None)
    env.pop("REOVIM_PERF_FRAME_TRACE", None)
    if variant == "on":
        env["REOVIM_STARTUP_TRACE"] = "1"
    origin = mmap.mmap(-1, 16)
    chunks, result = [], {"variant": variant, "success": False}
    socket = str(directory / "editor.sock")
    pid, fd = pty.fork()
    if pid == 0:
        fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 80, 0, 0))
        origin[:] = struct.pack("!QQ", time.monotonic_ns(),
                                time.thread_time_ns())
        os.execve(binary, [binary, "--socket", socket,
                          str(directory / "startup.txt")], env)
    alive = True
    try:
        if early_key:
            # Raw before injection prevents cooked echo/canonical buffering.
            tty.setraw(fd)
            result["key_injected_ns"] = time.monotonic_ns()
            os.write(fd, b"iX")
        deadline = time.monotonic() + 5
        pending = b""
        first = None
        while True:
            arrived = receive(fd, chunks, deadline)
            pending += chunks[-1]
            if END not in pending:
                continue
            frames = pending.split(END)
            pending = frames.pop()
            for frame in frames:
                plain = ANSI.sub(b"", frame)
                if b"one\r\ntwo" not in plain or b"startup.txt" not in frame:
                    continue
                if first is None:
                    first = arrived
                    (directory / "first.ansi").write_bytes(frame + END)
                if early_key and b"Xone\r\ntwo" in plain:
                    result["key_frame_ns"] = arrived
                    (directory / "key.ansi").write_bytes(frame + END)
            if first is not None and (not early_key or "key_frame_ns" in result):
                break
        started, cpu_started = struct.unpack("!QQ", origin[:])
        assert 0 < started <= first
        result.update(exec_ns=started, frame_ns=first,
                      endpoint_ns=first - started)
        if early_key:
            result.update(
                key_injection_offset_ns=result["key_injected_ns"] - started,
                key_from_exec_ns=result["key_frame_ns"] - started,
                key_latency_ns=result["key_frame_ns"] - result["key_injected_ns"])
        (directory / "process.status").write_bytes(
            Path(f"/proc/{pid}/status").read_bytes())
        if variant == "on":
            capture = snapshot(binary, socket, fd, chunks, directory)
            main = capture["spans"][0]
            assert started <= main["start_ns"] <= first
            result.update(capture=capture,
                process_start_ns=main["start_ns"] - started,
                process_start_cpu_ns=main["cpu_start_ns"] - cpu_started,
                handoff_observer_to_reader_ns=first - main["end_ns"])
        result["exit"] = stop(pid, fd, chunks, early_key)
        alive = False
        assert result["exit"] == 0
        assert (directory / "startup.txt").read_bytes() == FIXTURE
        result["success"] = True
    except BaseException:
        result["error"] = traceback.format_exc()
    finally:
        if alive:
            os.kill(pid, signal.SIGKILL)
            os.waitpid(pid, 0)
        os.close(fd)
        origin.close()
        (directory / "terminal.ansi").write_bytes(b"".join(chunks))
        (directory / "result.json").write_text(json.dumps(result, indent=2))
    return result


def summary(results):
    answer = {}
    for variant in ("pristine", "off", "on"):
        selected = [r for r in results if r["variant"] == variant]
        passed = [r for r in selected if r["success"]]
        if not selected:
            continue
        answer[variant] = {"attempts": len(selected),
            "failed": len(selected) - len(passed),
            "over_50ms": sum(r.get("endpoint_ns", 0) >= LIMIT
                             for r in selected),
            "endpoint_ns": distribution([r["endpoint_ns"] for r in passed])
                           if passed else None}
        for metric in ("key_injection_offset_ns", "key_from_exec_ns",
                       "key_latency_ns"):
            values = [r[metric] for r in passed if metric in r]
            if values:
                answer[variant][metric] = distribution(values)
    cycles = {}
    for record in results:
        cycles.setdefault(record["cycle"], {})[record["variant"]] = record
    answer["paired_endpoint_deltas_ns"] = {}
    for later, earlier in (("off", "pristine"), ("on", "off"),
                           ("on", "pristine")):
        pairs = [cycle for cycle in cycles.values()
                 if later in cycle and earlier in cycle]
        valid = [cycle for cycle in pairs
                 if cycle[later]["success"] and cycle[earlier]["success"]]
        values = [cycle[later]["endpoint_ns"] - cycle[earlier]["endpoint_ns"]
                  for cycle in valid]
        answer["paired_endpoint_deltas_ns"][f"{later}_minus_{earlier}"] = {
            "pairs": len(pairs), "failed_pairs": len(pairs) - len(valid),
            "distribution": distribution(values) if values else None}
    observed = [r for r in results if r["success"] and r["variant"] == "on"]
    answer["process_start_ns"] = distribution([
        r["process_start_ns"] for r in observed]) if observed else None
    answer["observer_body_ns"] = {metric: distribution([
        r["capture"]["observer_body_ns"][index] for r in observed])
        for index, metric in enumerate(("wall", "cpu"))} if observed else None
    phases = {}
    metrics = ("wall_ns", "cpu_ns", "exclusive_wall_ns", "exclusive_cpu_ns")
    for result in results:
        if not result["success"] or result["variant"] != "on":
            continue
        totals = {}
        for span in result["capture"]["spans"]:
            total = totals.setdefault(span["phase"], dict.fromkeys(metrics, 0))
            for metric in metrics:
                total[metric] += span[metric]
        for phase, total in totals.items():
            phases.setdefault(phase, []).append(total)
    answer["phases"] = {phase: {
        "observed_startups": len(spans),
        **{field: distribution([s[field] for s in spans]) for field in metrics}
    } for phase, spans in phases.items()}
    answer["phase_order"] = sorted(phases, key=lambda phase:
        answer["phases"][phase]["exclusive_wall_ns"]["p50"], reverse=True)
    return answer


def self_test():
    result = parse_capture(b"startup 1 complete\nobserver 1 2\n"
        b"retained_bytes 100\nspan 1 0 main 10 20 40 25\n"
        b"span 2 1 kernel.new 12 21 30 24\n")
    assert result["spans"][0]["exclusive_wall_ns"] == 12
    assert result["spans"][0]["exclusive_cpu_ns"] == 2
    assert distribution([1, 2, 3])["p99"] == 3
    pairs = summary([
        {"cycle": 0, "variant": "pristine", "success": True,
         "endpoint_ns": 10},
        {"cycle": 0, "variant": "off", "success": True,
         "endpoint_ns": 12},
    ])
    assert pairs["paired_endpoint_deltas_ns"]["off_minus_pristine"][
        "distribution"]["p50"] == 2
    try:
        parse_capture(b"startup 1 clock\n")
    except AssertionError:
        pass
    else:
        raise AssertionError("invalid clock accepted")


def syntax_inputs():
    paths = []
    module = os.environ.get("REOVIM_SYNTAX_MODULE")
    if module:
        paths.append(Path(module))
    parsers = os.environ.get("REOVIM_SYNTAX_PARSER_DIR")
    if parsers:
        paths.extend(sorted(Path(parsers).glob("*.so")))
    result = []
    for path in paths:
        with path.open("rb") as stream:
            digest = hashlib.file_digest(stream, "sha256").hexdigest()
        result.append({"path": str(path.resolve()), "sha256": digest})
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", nargs="?")
    parser.add_argument("directory", nargs="?")
    parser.add_argument("--pristine")
    parser.add_argument("--development", action="store_true")
    parser.add_argument("--early-key", action="store_true",
                        help="inject iX at launch; retain injection offset and "
                             "time to the first edited frame")
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args()
    if args.self_test:
        self_test()
        return 0
    if not args.binary or not args.directory:
        parser.error("BINARY and ARTIFACT-DIR are required")
    if not args.development and not args.pristine:
        parser.error("home measurements require --pristine BASE-BINARY")
    binary = str(Path(args.binary).resolve(strict=True))
    binaries = {"off": binary, "on": binary}
    if args.pristine:
        binaries["pristine"] = str(Path(args.pristine).resolve(strict=True))
    directory = Path(args.directory).resolve()
    directory.mkdir(parents=True, exist_ok=False)
    calibration = []
    with mmap.mmap(-1, 16) as origin:
        for _ in range(1000):
            before = time.monotonic_ns()
            origin[:] = struct.pack("!QQ", time.monotonic_ns(),
                                    time.thread_time_ns())
            calibration.append(time.monotonic_ns() - before)
    metadata = {"development_only": args.development,
        "early_key": args.early_key,
        "source": subprocess.check_output(["git", "rev-parse", "HEAD"],
                                           cwd=ROOT, text=True).strip(),
        "platform": platform.platform(), "python": sys.version,
        "builder_toolchain_environment": os.environ.get("RUSTUP_TOOLCHAIN"),
        "clock": vars(time.get_clock_info("monotonic")),
        "boot_id": Path("/proc/sys/kernel/random/boot_id").read_text().strip(),
        "samples_per_variant": 1 if args.development else 50,
        "syntax_inputs": syntax_inputs(),
        "cache_policy": "binary/module inputs read for provenance before "
                        "starts; no startup sample discarded",
        "syntax_environment": {k: v for k, v in os.environ.items()
            if k.startswith("REOVIM_SYNTAX_") or k == "REOVIM_PERF_PROBES"},
        "endpoint": "child monotonic stamp immediately before execve to "
                    "first complete PTY frame; excludes tmux/shell startup",
        "anchor_calibration_ns": calibration,
        "binaries": {key: {"path": value, "sha256": hashlib.sha256(
            Path(value).read_bytes()).hexdigest()} for key, value in binaries.items()}}
    (directory / "environment.json").write_text(json.dumps(metadata, indent=2))
    results = []
    variants = list(binaries)
    for cycle in range(metadata["samples_per_variant"]):
        order = variants[cycle % len(variants):] + variants[:cycle % len(variants)]
        for variant in order:
            record = attempt(binaries[variant], variant,
                             directory / f"{cycle:02d}-{variant}", args.early_key)
            record.update(cycle=cycle, loadavg=os.getloadavg())
            results.append(record)
            with (directory / "samples.jsonl").open("a") as stream:
                stream.write(json.dumps(record) + "\n")
    report = {"success": all(r["success"] for r in results),
              "development_only": args.development, **summary(results)}
    (directory / "result.json").write_text(json.dumps(report, indent=2))
    print(json.dumps({k: v for k, v in report.items()
                      if k not in ("phases", "phase_order")}, indent=2))
    return 0 if report["success"] else 1


if __name__ == "__main__":
    sys.exit(main())
