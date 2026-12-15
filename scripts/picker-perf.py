#!/usr/bin/env python3
"""Picker journeys and 10k query latency: BINARY ARTIFACT-DIR."""

import errno
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import re
import select
import sys
import time
import traceback

HERE = Path(__file__).resolve().parent
SPEC = importlib.util.spec_from_file_location(
    "collector", HERE / "picker-collector.py")
m = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(m)


class Editor(m.Editor):
    def __init__(self, *args):
        self.step = "startup"
        self.progress = []
        self.completed = None
        super().__init__(*args)

    def frame(self, deadline):
        received = self.received
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError("no complete frame before step deadline")
            if m.END in self.pending:
                break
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
                raise RuntimeError("frame exceeds 2 MiB collector bound")
        frame, self.pending = self.pending.split(m.END, 1)
        self.received = received
        self.record_progress(m.ANSI.sub(b"", frame))
        return frame + m.END

    def record_progress(self, plain):
        loading = re.search(rb"\[loading (\d+)\]", plain)
        if loading:
            count = int(loading[1])
            if not self.progress or self.progress[-1]["loaded"] != count:
                row = dict(loaded=count, received_ns=self.received)
                self.progress.append(row)
                with (self.directory / "progress.jsonl").open("a") as log:
                    log.write(json.dumps(row) + "\n")
        elif self.progress and b"Files> " in plain and self.completed is None:
            self.completed = self.received

    def start(self):
        frame = self.frame(time.monotonic() + 60)
        self.signature = self.semantic(frame)
        (self.directory / "startup.ansi").write_bytes(frame)
        self.settle(time.monotonic() + 60)

    def settle(self, deadline):
        while self.pending or select.select([self.fd], [], [], .005)[0]:
            self.signature = self.semantic(self.frame(deadline))

    def drawer_visible(self):
        # Above the footer the one-line fixture leaves the drawer area blank.
        rows = self.signature[0].split(b"\r\n")
        return any(row.strip() for row in rows[-1 - len(rows) // 3:-1])

    def query_present(self, expected):
        plain, (row, column), _ = self.signature
        line = plain.split(b"\r\n")[int(row) - 1]
        # The one-line fixture can have a Git addition sign before its text.
        if column == b"2":
            line = line.removeprefix(b"+")
        text = line.split(b"  [loading ", 1)[0]
        return text.startswith(expected) and not text[len(expected):].strip(b" ")

    def key(self, key, operation, measured=False, expected=None,
            drawer=None, deadline=None):
        attempt = dict(operation=operation, key_hex=key.hex(),
                       measured=measured, success=False)
        try:
            self.step = operation
            if deadline is None:
                deadline = time.monotonic() + (2 if drawer is True else 60)
            self.settle(deadline)
            start = time.perf_counter_ns()
            assert os.write(self.fd, key) == len(key)
            frame = self.changed_frame(start, attempt, deadline)
            while ((expected is not None and not self.query_present(expected))
                   or (drawer is not None and self.drawer_visible() != drawer)):
                attempt.setdefault("preceding_unrelated_frames_ns", []).append(
                    self.received - start)
                frame = self.frame(deadline)
                self.signature = self.semantic(frame)
            attempt["endpoint_ns"] = self.received - start
            attempt["success"] = True
            return frame
        except BaseException as error:
            if expected is not None:
                self.step += f" expected={expected!r}"
            attempt["error"] = repr(error)
            raise
        finally:
            self.samples.append(attempt)
            self.attempts.write(json.dumps(attempt) + "\n")
            self.attempts.flush()

    def text(self, text, prompt=b"Files> "):
        query = b""
        for byte in text:
            query += bytes([byte])
            self.key(bytes([byte]), "type-query",
                     expected=prompt + query)

    def capture(self, name):
        self.step = name
        self.settle(time.monotonic() + 60)
        (self.directory / (name + ".txt")).write_bytes(self.signature[0])
        cursor = [value.decode() for value in self.signature[1]]
        (self.directory / (name + ".cursor.json")).write_text(
            json.dumps(cursor))


def fixture(directory):
    source = Path(os.environ.get(
        "REOVIM_PICKER_SOURCE", directory / "source")).resolve()
    expected = {f"candidate{index:05}.txt" for index in range(10000)}
    if not source.exists():
        source.mkdir()
        for index in range(10000):
            (source / f"candidate{index:05}.txt").write_bytes(
                f"file {index}\n".encode())
        (source / ".gitignore").write_bytes(b".gitignore\nignored/\n")
        ignored = source / "ignored"
        ignored.mkdir()
        for index in range(10000):
            (ignored / f"ignored{index:05}.txt").write_bytes(b"ignored\n")
    actual = set()
    for index, entry in enumerate(source.iterdir()):
        assert index < 10002, "fixture has unexpected entries"
        actual.add(entry.name)
    controlled = actual == expected | {".gitignore", "ignored"}
    assert actual == expected or controlled, "unexpected fixture paths"
    if controlled:
        with (source / ".gitignore").open("rb") as file:
            assert file.read(64) == b".gitignore\nignored/\n"
        ignored_names = set()
        for index, entry in enumerate((source / "ignored").iterdir()):
            assert index < 10000, "unexpected ignored fixture entries"
            ignored_names.add(entry.name)
        assert ignored_names == {f"ignored{i:05}.txt" for i in range(10000)}
    for index in (0, 9999):
        path = source / f"candidate{index:05}.txt"
        assert path.is_file(), path
        with path.open("rb") as file:
            assert file.read(16) == f"file {index}\n".encode(), path
    (directory / "fixture.rs").symlink_to(source / "candidate00000.txt")
    return source, 10000 if controlled else 0


def loading(editor, result):
    deadline = time.monotonic() + 60
    while b"[loading " in editor.signature[0]:
        editor.key(b"a", "loading-query-insert", expected=b"Files> a",
                   deadline=deadline)
        editor.key(b"\x7f", "loading-query-backspace", expected=b"Files> ",
                   deadline=deadline)
    assert editor.completed is not None, editor.signature[0]
    result["loading_input"] = {
        op: m.distribution([sample["endpoint_ns"] for sample in editor.samples
                            if sample["operation"] == op])
        for op in ("loading-query-insert", "loading-query-backspace")}
    result["loading_progress_frames"] = len(editor.progress)
    duration = editor.completed - editor.progress[0]["received_ns"]
    result["loading_completion_ns"] = duration
    result["loading_pages_per_second"] = (
        len(editor.progress) - 1) * 1e9 / duration
    result["presentation_intervals_include_idle_wait_ns"] = [
        after["received_ns"] - before["received_ns"]
        for before, after in zip(editor.progress, editor.progress[1:])]
    editor.capture("files-complete")


def queries(editor, result):
    for index in range(210):
        editor.key(b"a", "query-insert", index >= 10, b"Files> a")
        editor.key(b"\x7f", "query-backspace", index >= 10, b"Files> ")
    samples = [sample for sample in editor.samples if sample["measured"]]
    result["operations"] = {
        op: m.distribution([sample["endpoint_ns"] for sample in samples
                            if sample["operation"] == op])
        for op in ("query-insert", "query-backspace")}
    result["attempts"] = len(samples)
    assert len(samples) == 400
    result["over_limit"] = [sample for sample in samples
                            if sample["endpoint_ns"] >= m.LIMIT]
    result["query_p99_success"] = all(
        row["p99"] < m.LIMIT for row in result["operations"].values())
    result["query_success"] = not result["over_limit"]


def journeys(editor):
    editor.text(b"candidate09999")
    editor.capture("narrowed")
    editor.key(b"\r", "choose-file", expected=b"file 9999")
    editor.capture("chosen")
    editor.key(b" fb", "open-buffers", expected=b"Buffers> ")
    editor.capture("buffers")
    editor.text(b"fixture.rs", b"Buffers> ")
    editor.key(b"\r", "choose-buffer", expected=b"file 0")
    editor.capture("buffer-chosen")
    editor.key(b"\x1bx", "open-commands", expected=b"Commands> ")
    editor.capture("commands")
    editor.text(b"nohlsearch", b"Commands> ")
    editor.key(b"\r", "choose-command", expected=b"file 0")
    editor.capture("command-chosen")


def visible_hints(editor, result):
    for index in range(210):
        editor.key(b" ", "whichkey-prefix", drawer=True)
        if index == 0:
            editor.capture("whichkey-visible")
            capture = m.subprocess.check_output(
                ["tmux", "capture-pane", "-p", "-e"])
            (editor.directory / "whichkey-visible.tmux.ansi").write_bytes(
                capture)
        editor.key(b"\x1b", "whichkey-cancel", index >= 10, drawer=False)
    samples = [sample for sample in editor.samples
               if sample["operation"] == "whichkey-cancel"
               and sample["measured"]]
    result["whichkey_attempts"] = len(samples)
    assert len(samples) == 200
    result["whichkey_visible_input_ns"] = m.distribution(
        [sample["endpoint_ns"] for sample in samples])
    result["whichkey_over_limit"] = [sample for sample in samples
                                    if sample["endpoint_ns"] >= m.LIMIT]
    result["whichkey_success"] = not result["whichkey_over_limit"]


def recorded_environment(binary, source, ignored_files, mode):
    return dict(
        binary=binary, binary_sha256=hashlib.sha256(
            Path(binary).read_bytes()).hexdigest(),
        probe_mode=mode,
        source=str(source), loadavg=os.getloadavg(), cpus=os.cpu_count(),
        endpoint="before PTY write to complete requested cursor-show frame",
        limit_ns=m.LIMIT, fixture_files=10000,
        ignored_fixture_files=ignored_files)


def pane(binary, directory):
    source, ignored_files = fixture(directory)
    mode = os.environ.setdefault("REOVIM_PERF_PROBES", "all")
    environment = recorded_environment(binary, source, ignored_files, mode)
    (directory / "environment.json").write_text(
        json.dumps(environment, indent=2))
    previous = Path.cwd()
    os.chdir(source)
    editor = None
    result = {"success": False}
    try:
        editor = Editor(binary, directory)
        editor.start()
        result["calibration_ns"] = m.distribution(m.calibration())
        opened = editor.key(b" ff", "open-10000", expected=b"Files> ")
        result["open_10000_ns"] = editor.samples[-1]["endpoint_ns"]
        (directory / "files.ansi").write_bytes(opened)
        editor.capture("files")
        loading(editor, result)
        queries(editor, result)
        journeys(editor)
        visible_hints(editor, result)
        result["loading_success"] = all(
            row["max"] < m.LIMIT for row in result["loading_input"].values())
        result["open_success"] = result["open_10000_ns"] < m.LIMIT
        result["success"] = (result["query_success"]
                             and result["loading_success"]
                             and result["open_success"]
                             and result["whichkey_success"])
    except BaseException:
        result["error"] = traceback.format_exc()
        if editor:
            result["step"] = editor.step
            if editor.signature:
                result["screen"] = editor.signature[0].decode(errors="replace")
    finally:
        if editor:
            editor.close()
        os.chdir(previous)
        m.publish_result(directory, result)
    return m.result_code(result)


if __name__ == "__main__":
    if sys.argv[1:] == ["--self-test"]:
        editor = Editor.__new__(Editor)
        blank = b"file 0" + b"\r\n" * 22
        editor.signature = (blank + b"\r\nstatus only", None, None)
        assert not editor.drawer_visible()
        editor.signature = (blank + b"f  renamed\r\nstatus", None, None)
        assert editor.drawer_visible()
        editor.progress = []
        editor.pending = m.END
        editor.received = 0
        try:
            editor.frame(time.monotonic())
        except TimeoutError:
            pass
        else:
            raise AssertionError("expired drawer wait read another frame")
        from io import StringIO
        from unittest.mock import patch
        cursor = b"\x1b[2;1H" + m.END
        changed = blank + b"f  changed\r\nstatus" + cursor
        cleared = blank + b"\r\nstatus" + cursor
        editor.shape, editor.fd = None, -1
        editor.attempts, editor.samples = StringIO(), []
        editor.pending = changed + cleared
        with (patch.object(editor, "settle"),
              patch.object(os, "write", return_value=1)):
            frame = editor.key(b"\x1b", "whichkey-cancel", drawer=False)
        assert frame == cleared and not editor.drawer_visible()
    try:
        sys.exit(m.main(__file__, pane))
    except Exception:
        traceback.print_exc()
        sys.exit(2)
