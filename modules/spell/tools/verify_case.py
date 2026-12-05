#!/usr/bin/env python3
"""Independently decode pinned C inputs and verify every scalar projection."""

import argparse
import ast
from bisect import bisect_right
import hashlib
import json
from pathlib import Path
import re
import struct


BOUNDARY = {
    "OTHER": 1, "CR": 2, "LF": 3, "CONTROL": 4, "EXTEND": 5,
    "L": 6, "V": 7, "T": 8, "LV": 9, "LVT": 10,
    "REGIONAL_INDICATOR": 11, "SPACINGMARK": 12, "PREPEND": 13,
    "ZWJ": 14, "EXTENDED_PICTOGRAPHIC": 19,
}
INDIC = {"NONE": 0, "LINKER": 1, "CONSONANT": 2, "EXTEND": 3}


def body(text, name):
    start = text.index(name + "[]")
    start = text.index("{", start)
    return text[start + 1:text.index("};", start)]


def reference(root):
    upstream = root / "inputs/utf8proc-v2.12.0"
    header = (upstream / "utf8proc.h").read_text()
    for group, names in (("BOUNDCLASS", BOUNDARY),
                         ("INDIC_CONJUNCT_BREAK", INDIC)):
        for name, value in names.items():
            declaration = rf"UTF8PROC_{group}_{name}\s*=\s*{value}\b"
            assert re.search(declaration, header), declaration
    text = (upstream / "utf8proc_data.c").read_text()
    vectors = {}
    for name in ("stage1table", "stage2table", "sequences"):
        vectors[name] = ast.literal_eval(
            "[" + body(text, "utf8proc_" + name) + "]")
    records = []
    for line in body(text, "utf8proc_properties").splitlines():
        if not line.strip():
            continue
        fields = line.strip().removeprefix("{").removesuffix(",")
        fields = fields.removesuffix("}").split(",")
        assert len(fields) == 21
        records.append(tuple(field.strip() for field in fields))

    def get(code):
        page, offset = divmod(code, 256)
        index = vectors["stage1table"][page] + offset
        return records[vectors["stage2table"][index]]

    def read_scalar(position):
        first = vectors["sequences"][position]
        size = 2 if 0xD800 <= first <= 0xDBFF else 1
        units = vectors["sequences"][position:position + size]
        encoded = struct.pack("<" + "H" * size, *units)
        result = encoded.decode("utf-16-le")
        assert len(result) == 1
        return ord(result), position + size

    def case(code, field):
        raw = get(code)[field]
        return code if raw == "UINT16_MAX" else read_scalar(int(raw))[0]

    def fold(code):
        if code == 0xDF or code == 0x130:
            return code
        pending = [(code, 0)]
        result = []
        while pending:
            current, depth = pending.pop()
            assert depth <= 8
            raw = get(current)[5]
            if raw == "UINT16_MAX":
                result.append(current)
                continue
            encoded = int(raw)
            size, position = divmod(encoded, 16384)
            if size == 3:
                size = vectors["sequences"][position]
                position += 1
            decoded = []
            for _ in range(size + 1):
                value, position = read_scalar(position)
                decoded.append((value, depth + 1))
            pending.extend(reversed(decoded))
        return result[0] if len(result) == 1 else code

    nvim = (root / "inputs/neovim-v0.12.6/src/nvim/mbyte.c").read_text()
    content = body(nvim, "classes")
    classes = []
    for line in content.splitlines():
        literal = line.partition("//")[0].strip().removesuffix(",")
        if literal:
            classes.append(ast.literal_eval(
                literal.replace("{", "(").replace("}", ")")))
    assert len(classes) == 71
    class_starts = [row[0] for row in classes]

    def value(code):
        fields = get(code)
        bc = BOUNDARY[fields[19].removeprefix("UTF8PROC_BOUNDCLASS_")]
        icb = INDIC[fields[20].removeprefix("UTF8PROC_INDIC_CONJUNCT_BREAK_")]
        index = bisect_right(class_starts, code) - 1
        kind = 2
        if index >= 0 and code <= classes[index][1]:
            kind = classes[index][2]
        if bc == 11 or bc == 19:
            kind = 3
        word = kind >= 2 and kind not in (3, 0x2070, 0x2080)
        return (code >= 256 and not word, (bc, icb),
                case(code, 6), case(code, 7), fold(code))

    return value


def output_tables(text):
    result = {}
    for name in ("NONWORD", "PROPERTIES", "UPPER", "LOWER", "FOLD"):
        start = text.index("const " + name + ":")
        start = text.index("= &[", start) + len("= &")
        rows = ast.literal_eval(text[start:text.index("];", start) + 1])
        last = -1
        for row in rows:
            assert last < row[0] <= row[1] <= 0x10FFFF, (name, row)
            last = row[1]
        result[name] = ([row[0] for row in rows], rows)
    return result


def lookup(table, code, default):
    starts, rows = table
    index = bisect_right(starts, code) - 1
    if index < 0 or code > rows[index][1]:
        return default
    return rows[index][2:]


def verify(root, text):
    tables = output_tables(text)
    expected = reference(root)
    scalars = 0
    hangul = 0
    for code in range(0x110000):
        if 0xD800 <= code <= 0xDFFF:
            continue
        actual = [lookup(tables["NONWORD"], code, None) is not None]
        pair = lookup(tables["PROPERTIES"], code, (1, 0))
        if 0xAC00 <= code <= 0xD7A3:
            assert pair == (1, 0), hex(code)
            pair = (9 + ((code - 0xAC00) % 28 != 0), 0)
            hangul += 1
        actual.append(pair)
        for name in ("UPPER", "LOWER", "FOLD"):
            actual.append(code + lookup(tables[name], code, (0,))[0])
        want = expected(code)
        assert tuple(actual) == want, (hex(code), actual, want)
        scalars += 1
    return {
        "status": "PASS",
        "valid_scalars_checked": scalars,
        "scalar_values_compared": scalars * 6,
        "hangul_scalars_checked": hangul,
        "rows": {name: len(rows) for name, (_, rows) in tables.items()},
        "scope": "data projection only; no runtime algorithm executed",
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("manifest", type=Path)
    parser.add_argument("data", type=Path)
    args = parser.parse_args()
    manifest = json.loads(args.manifest.read_text())
    assert len(manifest["files"]) == 12
    for item in manifest["files"]:
        path = args.manifest.parent / item["path"]
        assert path.resolve().is_relative_to(args.manifest.parent.resolve())
        assert path.is_file() and not path.is_symlink()
        assert path.stat().st_size <= 4 << 20
        content = path.read_bytes()
        assert len(content) == item["bytes"]
        assert hashlib.sha256(content).hexdigest() == item["sha256"]
    text = args.data.read_text()
    assert len(text.encode()) <= 1 << 20
    assert all(len(line) <= 80 for line in text.splitlines())
    report = verify(args.manifest.parent, text)
    report["data_sha256"] = hashlib.sha256(text.encode()).hexdigest()
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
