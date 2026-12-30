#!/usr/bin/env bash
# Pack the release editor, the syntax payload and its parsers for Linux.
# usage: scripts/package.sh OUT-DIR ; needs a clean tree, cc and a network
# or the source cache that syntax-install.sh keeps.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$root"
[[ $# -eq 1 ]] || { echo 'usage: scripts/package.sh OUT-DIR' >&2; exit 2; }
[[ -z "$(git status --porcelain)" ]] \
    || { echo 'package.sh: the tree has changes' >&2; exit 1; }
mkdir -p "$1"
out="$(cd "$1" && pwd -P)"
version="$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)"
name="reovim-$version-x86_64-unknown-linux-gnu"
[[ ! -e "$out/$name" ]] \
    || { echo "package.sh: $out/$name exists" >&2; exit 1; }

RUSTUP_TOOLCHAIN="$(./scripts/check-cache.sh toolchain)"
export RUSTUP_TOOLCHAIN
export RUSTFLAGS="--remap-path-prefix=$root=. \
--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=cargo \
--remap-path-prefix=$(rustc --print sysroot)=rust"
CARGO_TARGET_DIR="$root/target/package" \
    cargo build --release --locked -p reovim --bin reovim

share="$out/$name/share/reovim"
mkdir -p "$out/$name/bin" "$share/lib"
cp "$root/target/package/release/reovim" "$out/$name/bin/reovim"
REOVIM_SYNTAX_MODULE="$share/lib/syntax.rvm" \
    REOVIM_SYNTAX_PARSER_DIR="$share/site/parser" \
    REOVIM_SYNTAX_CACHE_DIR="$root/target/syntax/sources" \
    ./scripts/syntax-install.sh \
        rust c markdown markdown_inline python lua toml json fipe html
cp LICENSE README.md CHANGELOG.md "$out/$name/"
cp modules/syntax/NOTICE "$share/lib/syntax.NOTICE"
# The licence files of every crate in the binary, and of the C runtime.
licences="$out/$name/licences"
mkdir -p "$licences/tree-sitter"
find modules/syntax/vendor -iname '*licen[cs]e*' -type f \
    -exec cp {} "$licences/tree-sitter/" \;
cp modules/syntax/vendor/NOTICE "$licences/tree-sitter/"
cargo tree --locked -p reovim -e normal --prefix none \
    --target x86_64-unknown-linux-gnu --format '{p}|{l}' \
    | sed 's/ (.*)|/|/; s/ (\*)$//' | sort -u \
    | while IFS='|' read -r crate licence; do
        [[ "$crate" != reovim* ]] || continue
        source="$(find "${CARGO_HOME:-$HOME/.cargo}/registry/src" -maxdepth 2 \
            -type d -name "${crate/ v/-}" | head -n 1)"
        [[ -n "$source" ]] \
            || { echo "package.sh: no source of $crate" >&2; exit 1; }
        mkdir -p "$licences/${crate/ v/-}"
        printf '%s: %s\n' "$crate" "$licence" >>"$licences/CRATES"
        find "$source" -maxdepth 1 -type f \
            \( -iname 'licen[cs]e*' -o -iname 'copying*' \
                -o -iname 'notice*' \) \
            -exec cp {} "$licences/${crate/ v/-}/" \;
    done
tar -C "$out" --sort=name --owner=0 --group=0 --numeric-owner \
    --mtime="@$(git log -1 --format=%ct)" -czf "$out/$name.tar.gz" "$name"
(cd "$out" && sha256sum "$name.tar.gz" | tee "$name.tar.gz.sha256")
