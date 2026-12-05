# Private spelling data maintenance

Normal builds use checked-in constants; they require neither Python nor
installed Neovim/utf8proc. This is one pinned, offline maintenance conversion.
`case-inputs.json` identifies the exact upstream commit URLs, file sizes and
SHA256 values. Assemble those original files under the recorded relative
paths beside a copy of that manifest. Inputs are not fetched during builds.

Run from the repository root, supplying that prepared external manifest:

```sh
python3 modules/spell/tools/project_case.py /path/to/inputs.json \
  modules/spell/src/personal/case/data.rs
python3 modules/spell/tools/verify_case.py /path/to/inputs.json \
  modules/spell/src/personal/case/data.rs
cargo fmt --all
```

The independent verifier imports no projector code. It decodes the original
C arrays separately, compares all valid Unicode scalars, and checks the
algorithmic Hangul projection. It verifies data, not runtime state machines.
The module's tests also exercise the pinned Unicode grapheme fixture and
Neovim adjustments. Neither check replaces real Fs/Module/CLI or full gates.

The fixed profile is Neovim0.12.6 with utf8proc2.12.0/Unicode18; upstream
Neovim's bundled2.11.3 is a distinct target. The constants are modified
projections and the Rust algorithms are modified translations. NOTICE and
licenses retain original source and data attribution. Review those terms
and the complete profile before regenerating; this tool never auto-upgrades.
