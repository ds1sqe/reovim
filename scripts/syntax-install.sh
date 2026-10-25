#!/usr/bin/env bash
# Install the syntax payload, pinned parsers and queries outside the editor.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
pins="$root/modules/syntax/parsers.tsv"
closure="$root/modules/syntax/query-closure.tsv"
if [[ -n "${REOVIM_SYNTAX_PARSER_DIR:-}" ]]; then
    parser_dir="$REOVIM_SYNTAX_PARSER_DIR"
elif [[ -n "${XDG_DATA_HOME:-}" ]]; then
    parser_dir="$XDG_DATA_HOME/reovim/site/parser"
else
    parser_dir="${HOME:?HOME is required}/.local/share/reovim/site/parser"
fi
site="$(dirname "$parser_dir")"
if [[ -n "${REOVIM_SYNTAX_CACHE_DIR:-}" ]]; then
    cache="$REOVIM_SYNTAX_CACHE_DIR"
else
    cache_base="${XDG_CACHE_HOME:-${HOME:?HOME is required}/.cache}"
    cache="$cache_base/reovim/syntax"
fi

fail() {
    printf 'syntax-install: %s\n' "$*" >&2
    exit 1
}

[[ $# -gt 0 ]] || fail 'usage: scripts/syntax-install.sh LANG...'
for lang in "$@"; do
    [[ "$lang" =~ ^[a-z][a-z0-9_]*$ ]] || fail "invalid language: $lang"
    awk -F '\t' -v name="$lang" '$1 == name { found=1 } END { exit !found }' \
        "$pins" || fail "unknown language: $lang"
done
mkdir -p "$cache" "$parser_dir" "$site/parser-info" "$site/queries"
# Check and test processes can share pinned archives and installation paths.
exec 9>"$cache/install.lock"
flock 9
work="$(mktemp -d "$cache/install.XXXXXXXX")"
trap 'rm -rf -- "$work"' EXIT

pin() {
    local wanted="$1"
    local name
    while IFS=$'\t' read -r name repo revision location generate; do
        [[ "$name" == "$wanted" ]] && return 0
    done <"$pins"
    fail "no source pin for $wanted"
}

source_tree() {
    local key archive stage url
    [[ "$repo" =~ ^https://github.com/[a-zA-Z0-9_.-]+/[a-zA-Z0-9_.-]+$ ]] \
        || fail "unsupported source URL: $repo"
    [[ "$revision" =~ ^[0-9a-f]{40}$ ]] || fail 'expected immutable commit'
    key="${repo#https://github.com/}-$revision"
    key="${key//\//--}"
    archive="$cache/$key.tar.gz"
    tree="$cache/$key"
    [[ -d "$tree" ]] && return
    if [[ ! -f "$archive" ]]; then
        printf 'syntax-install: fetching %s at %s\n' "$repo" "$revision"
        url="https://codeload.github.com/${repo#https://github.com/}"
        curl --fail --location --retry 2 --silent --show-error \
            "$url/tar.gz/$revision" \
            -o "$work/source.tar.gz" \
            || fail "fetch failed; offline use needs cached source: $repo"
        mv "$work/source.tar.gz" "$archive"
    fi
    stage="$work/source"
    mkdir "$stage"
    tar -xzf "$archive" --strip-components=1 -C "$stage" \
        || fail "invalid source archive: $archive"
    mv "$stage" "$tree"
}

licences() {
    local source="$1" label="$2" file
    for file in "$source"/LICENSE* "$source"/LICENCE* \
        "$source"/COPYING* "$source"/NOTICE*; do
        [[ -f "$file" ]] || continue
        cp "$file" "$work/licences/$label-$(basename "$file")"
    done
}

queries() {
    local lang="$1" owner source path origin source_root plugin_query
    plugin_query="plugins/markdown/queries/$lang/decorations.scm"
    while IFS=$'\t' read -r owner source path origin; do
        [[ "$owner" == "$lang" ]] || continue
        [[ "$path" != /* && "$path" != *..* ]] \
            || fail "invalid query path: $path"
        origin="${origin:-$path}"
        [[ "$origin" != /* && "$origin" != *..* ]] \
            || fail "invalid query source path: $origin"
        if [[ "$source" == @reovim ]]; then
            [[ "$origin" == "$plugin_query" ]] \
                || fail "invalid Plugin query source: $origin"
            source_root="$root"
            origin="$root/$origin"
        else
            pin "$source"
            source_tree
            source_root="$tree"
            origin="$tree/$location/$origin"
        fi
        [[ -f "$origin" ]] || fail "missing query: $path"
        mkdir -p "$work/queries/$(dirname "$path")"
        cp "$origin" "$work/queries/$path"
        licences "$source_root" "${source#@}"
    done <"$closure"
}

complete() {
    local lang="$1" destination="$2" owner source path origin
    [[ -f "$parser_dir/$lang.so" \
        && -f "$destination.licences/NOTICE" ]] || return 1
    while IFS=$'\t' read -r owner source path origin; do
        [[ "$owner" == "$lang" ]] || continue
        [[ -f "$site/queries/$path" ]] || return 1
    done <"$closure"
}

install_parser() {
    local lang="$1" grammar_revision src destination
    local owner source path origin blob plugin_query
    local -a sources
    plugin_query="plugins/markdown/queries/$lang/decorations.scm"
    pin "$lang"
    grammar_revision="$revision"
    printf '%s\n' "$revision" >"$work/revision"
    {
        awk -F '\t' '$1 ~ /^@/' "$pins"
        awk -F '\t' -v name="$lang" '$1 == name' "$closure"
        while IFS=$'\t' read -r owner source path origin; do
            [[ "$owner" == "$lang" && "$source" == @reovim ]] || continue
            [[ "$origin" == "$plugin_query" ]] \
                || fail "invalid Plugin query source: $origin"
            blob="$(git -C "$root" hash-object --no-filters -- "$origin")" \
                || fail "cannot identify Plugin query: $origin"
            printf 'git-blob\t%s\t%s\n' "$origin" "$blob"
        done <"$closure"
    } >"$work/query-pins"
    destination="$site/parser-info/$lang"
    if complete "$lang" "$destination" \
        && cmp -s "$work/revision" "$destination.revision" \
        && cmp -s "$work/query-pins" "$destination.queries"; then
        printf 'syntax-install: %s at %s is installed\n' "$lang" "$revision"
        return
    fi
    source_tree
    src="$tree/$location"
    mkdir -p "$work/licences" "$work/queries"
    licences "$tree" "$lang"
    {
        printf 'Parser/query origins; upstream licences are alongside.\n'
        awk -F '\t' -v name="$lang" '$1 == name' "$pins"
        cat "$work/query-pins"
    } >"$work/licences/NOTICE"
    if [[ "$generate" == true ]]; then
        command -v tree-sitter >/dev/null \
            || fail "$lang needs tree-sitter generate; CLI is absent"
        cp -R "$src" "$work/grammar"
        src="$work/grammar"
        (cd "$src" && tree-sitter generate)
    elif [[ "$generate" != false ]]; then
        fail "invalid generate flag for $lang: $generate"
    fi
    [[ -f "$src/src/parser.c" ]] || fail "no generated parser for $lang"
    sources=("$src/src/parser.c")
    [[ ! -f "$src/src/scanner.c" ]] || sources+=("$src/src/scanner.c")
    printf '{ global: tree_sitter_%s; tree_sitter_%s_external_scanner_*;' \
        "$lang" "$lang" >"$work/exports"
    printf ' local: *; };\n' >>"$work/exports"
    cc -O2 -fPIC -shared -std=c11 -I "$src/src" "${sources[@]}" \
        -Wl,-z,defs -Wl,--version-script="$work/exports" \
        -o "$work/parser.so"
    queries "$lang"
    mkdir -p "$destination.licences"
    cp "$work/licences/"* "$destination.licences/"
    cp -R "$work/queries/." "$site/queries/"
    destination="$site/parser-info/$lang"
    # Rename on the destination filesystem; a loaded old parser stays valid.
    cp "$work/parser.so" "$parser_dir/.$lang.so.new"
    mv "$parser_dir/.$lang.so.new" "$parser_dir/$lang.so"
    cp "$work/query-pins" "$destination.queries.new"
    mv "$destination.queries.new" "$destination.queries"
    cp "$work/revision" "$destination.revision.new"
    mv "$destination.revision.new" "$destination.revision"
    printf 'syntax-install: installed %s at %s\n' "$lang" "$grammar_revision"
    rm -rf -- "$work/licences" "$work/queries" "$work/grammar"
}

for lang in "$@"; do
    install_parser "$lang"
done

if [[ -n "${REOVIM_SYNTAX_MODULE:-}" ]]; then
    payload="$REOVIM_SYNTAX_MODULE"
else
    data="${XDG_DATA_HOME:-${HOME:?HOME is required}/.local/share}"
    payload="$data/reovim/lib/syntax.rvm"
fi
"$root/modules/syntax/build" "$work/syntax.rvm"
mkdir -p "$(dirname "$payload")"
# Rename on the destination filesystem, preserving any loaded old payload.
cp "$work/syntax.rvm" "$payload.new"
mv "$payload.new" "$payload"
printf 'syntax-install: installed payload at %s\n' "$payload"
