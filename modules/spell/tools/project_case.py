#!/usr/bin/env python3
"""Project explicit pinned inputs into private offline Spell constants."""

import argparse
import hashlib
import json
from pathlib import Path
import re


LIMIT = 0x110000
PINS = {
    "neovim/neovim": "779c36969e31080503be2dfccbcc3f999e289606",
    "JuliaStrings/utf8proc": "79cdd5ab40c79afa559f689ffc13b76812dee1ac",
}
NVIM = "inputs/neovim-v0.12.6/"
UTF = "inputs/utf8proc-v2.12.0/"


def read_inputs(manifest_path):
    manifest = json.loads(manifest_path.read_text())
    for name, commit in PINS.items():
        assert manifest["pins"][name]["commit"] == commit, name
    files = manifest["files"]
    assert len(files) == 12
    result = {}
    for item in files:
        path = manifest_path.parent / item["path"]
        assert path.resolve().is_relative_to(manifest_path.parent.resolve())
        assert not path.is_symlink() and path.is_file(), path
        assert path.stat().st_size <= 4 << 20, path
        data = path.read_bytes()
        assert len(data) == item["bytes"], path
        assert hashlib.sha256(data).hexdigest() == item["sha256"], path
        assert item["path"] not in result
        result[item["path"]] = data.decode("utf-8")
    assert sum(item["bytes"] for item in files) <= 16 << 20
    return result


def array(text, name):
    pattern = rf"\b{name}\[\]\s*=\s*\{{(.*?)\}};"
    found = re.search(pattern, text, re.S)
    assert found is not None, name
    return found[1]


def numbers(text, name):
    body = array(text, name)
    return [int(value, 0) for value in body.split(",") if value.strip()]


def source(inputs):
    text = inputs[UTF + "utf8proc_data.c"]
    enums = dict(re.findall(
        r"\b(UTF8PROC_[A-Z_]+)\s*=\s*(\d+)",
        inputs[UTF + "utf8proc.h"],
    ))
    stage1 = numbers(text, "utf8proc_stage1table")
    stage2 = numbers(text, "utf8proc_stage2table")
    sequence = numbers(text, "utf8proc_sequences")
    properties = [
        [part.strip() for part in row.split(",")]
        for row in re.findall(r"\{([^{}]+)\}",
                              array(text, "utf8proc_properties"))
    ]
    assert len(stage1) == LIMIT // 256
    assert all(len(row) == 21 for row in properties)

    def property_at(code):
        return properties[stage2[stage1[code >> 8] + (code & 255)]]

    def decode(index):
        first = sequence[index]
        if first & 0xF800 == 0xD800:
            return (0x10000 + ((first & 1023) << 10)
                    + (sequence[index + 1] & 1023)), index + 2
        return first, index + 1

    def mapped(code, field):
        index = property_at(code)[field]
        return code if index == "UINT16_MAX" else decode(int(index))[0]

    def full_fold(code, depth=0):
        assert depth <= 8
        index = property_at(code)[5]
        if index == "UINT16_MAX":
            return [code]
        index = int(index)
        size = index >> 14
        position = index & 0x3FFF
        if size >= 3:
            size = sequence[position]
            position += 1
        result = []
        for _ in range(size + 1):
            value, position = decode(position)
            result.extend(full_fold(value, depth + 1))
        assert len(result) <= 32
        return result

    def folded(code):
        if code in (0xDF, 0x130):
            return code
        result = full_fold(code)
        return result[0] if len(result) == 1 else code

    def boundary(code):
        row = property_at(code)
        return int(enums[row[19]]), int(enums[row[20]])

    classes = re.search(
        r"\} classes\[\] = \{(.*?)\n  \};",
        inputs[NVIM + "src/nvim/mbyte.c"], re.S,
    )[1]
    classes = [tuple(int(value, 0) for value in row) for row in re.findall(
        r"\{\s*(0x[0-9a-f]+),\s*(0x[0-9a-f]+),\s*(0x[0-9a-f]+|\d+)",
        classes,
    )]
    assert len(classes) == 71
    exclusions = bytearray(LIMIT)
    for first, last, kind in classes:
        if kind < 2 or kind in (3, 0x2070, 0x2080):
            exclusions[first:last + 1] = b"\x01" * (last - first + 1)

    def values(code):
        bound, indic = boundary(code)
        excluded = code >= 256 and (exclusions[code] or bound in (11, 19))
        if 0xAC00 <= code <= 0xD7A3:
            expected = 9 if (code - 0xAC00) % 28 == 0 else 10
            assert (bound, indic) == (expected, 0), hex(code)
            bound, indic = 1, 0
        return (
            bool(excluded), (bound, indic), mapped(code, 6) - code,
            mapped(code, 7) - code, folded(code) - code,
        )

    return values


def project(values):
    defaults = (False, (1, 0), 0, 0, 0)
    tables = [[] for _ in defaults]
    starts = [0] * len(defaults)
    previous = values(0)
    for code in range(1, LIMIT + 1):
        current = values(code) if code < LIMIT else defaults
        for index, value in enumerate(current):
            if value == previous[index]:
                continue
            if previous[index] != defaults[index]:
                tables[index].append(
                    (starts[index], code - 1, previous[index]))
            starts[index] = code
        previous = current
    return dict(zip(("NONWORD", "PROPERTIES", "UPPER", "LOWER", "FOLD"),
                    tables))


def render(tables):
    lines = [
        "//! Private spelling data, generated by the maintainer projector.",
        "//! Modified projection: Neovim 0.12.6 + utf8proc 2.12.0/Unicode 18.",
        "//! Sources, exact pins and transforms: case-data input manifest.",
        "//! Retain Neovim/Vim, utf8proc MIT and Unicode license notices.",
        "//! Hangul AC00..D7A3 uses LV=9 for offset%28==0, else LVT=10.",
        "//! Other default properties are boundary OTHER=1 and Indic NONE=0.",
        "",
    ]
    for name, rows in tables.items():
        if name == "NONWORD":
            shape = "(u32, u32)"
            doc = "Inclusive nonword exclusions above Latin1, non-cjk profile."
        elif name == "PROPERTIES":
            shape = "(u32, u32, u8, u8)"
            doc = "Inclusive boundary/Indic ranges, excluding Hangul syllables."
        else:
            shape = "(u32, u32, i32)"
            doc = f"Inclusive {name.lower()} scalar delta ranges."
        lines.extend([f"/// {doc}",
                      f"pub(super) const {name}: &[{shape}] = &["])
        for first, last, value in rows:
            prefix = f"    (0x{first:04x}, 0x{last:04x}"
            suffix = "" if name == "NONWORD" else f", {value}"
            if name == "PROPERTIES":
                suffix = f", {value[0]}, {value[1]}"
            lines.append(prefix + suffix + "),")
        lines.extend(["];", ""])
    return "\n".join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("manifest", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    assert args.output.suffix == ".rs"
    assert args.output.resolve() != args.manifest.resolve()
    inputs = read_inputs(args.manifest)
    tables = project(source(inputs))
    text = render(tables)
    assert all(len(line) <= 80 for line in text.splitlines())
    args.output.write_text(text)
    print(json.dumps({
        "tables": {name: len(rows) for name, rows in tables.items()},
        "output_bytes": len(text.encode()),
        "output_sha256": hashlib.sha256(text.encode()).hexdigest(),
        "hangul_scalars_checked": 0xD7A3 - 0xAC00 + 1,
    }, indent=2))


if __name__ == "__main__":
    main()
