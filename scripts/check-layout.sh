#!/usr/bin/env bash
# Check the working copies of tracked files, including staged additions.
set -euo pipefail
export LC_ALL=C
unset RIPGREP_CONFIG_PATH
cd "$(dirname "$0")/.."
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
status=0

violation() {
    printf '%s: %s\n' "$1" "$2"
    status=1
}

declare -A generated=() limits=() inline=()
# modules/spell/tools/project_case.py
generated[modules/spell/src/personal/case/data.rs]=1
# modules/syntax/api/examples/c.rs
generated[modules/syntax/apis.h]=1
generated[modules/syntax/api/syntax.syntax.fipe]=1
generated[modules/syntax/api/syntax.view.fipe]=1
# modules/spell/api/examples/fipe.rs
generated[modules/spell/api/spell.spell.fipe]=1
generated[modules/spell/api/spell.spell_open.fipe]=1
generated[modules/spell/api/spell.spell_personal.fipe]=1
generated[modules/spell/api/spell.spell_query.fipe]=1
generated[modules/spell/api/spell.spell_format.fipe]=1

while IFS= read -r entry || [[ -n $entry ]]; do
    path=${entry% *}
    count=${entry##* }
    if [[ -z $path || $path == "$entry" || ! $count =~ ^[1-9][0-9]*$ ]]; then
        violation long-files.txt "expected path and line count: $entry"
    elif [[ -v limits[$path] ]]; then
        violation "$path" 'remove duplicate from long-files.txt'
    else
        limits[$path]=$count
    fi
done < scripts/layout/long-files.txt
while IFS= read -r path || [[ -n $path ]]; do
    if [[ -z $path || -v inline[$path] ]]; then
        violation inline-tests.txt "remove empty or duplicate entry: $path"
    else
        inline[$path]=1
    fi
done < scripts/layout/inline-tests.txt

# .s is ELF fixture data. Extensionless scripts need a shebang.
is_code() {
    local prefix
    case ${1##*/} in
        *.rs|*.fipe|*.sh|*.py|*.scm|*.lua|*.c|*.h|*.ts|*.mjs|*.html) return 0 ;;
        *.*) return 1 ;;
        *) IFS= read -r -N 2 prefix < "$1" && [[ $prefix == '#!' ]] ;;
    esac
}

code=()
production=()
git ls-files -z > "$scratch/tracked"
while IFS= read -r -d '' path; do
    # The bundled tree-sitter runtime belongs to upstream.
    [[ $path != modules/syntax/vendor/* && -f $path ]] || continue
    if [[ -v generated[$path] ]]; then
        unset 'generated[$path]'
        continue
    fi
    is_code "$path" || continue
    code+=("$path")
    case /$path in
        */tests.rs|*_tests.rs|*/tests/*) ;;
        *.rs) production+=("$path") ;;
    esac
done < "$scratch/tracked"
for path in "${!generated[@]}"; do
    violation "$path" 'generated file missing, remove stale exemption'
done

check_length() {
    local path=$1 count=$2 limit
    limit=${limits[$path]:-1000}
    if (( count <= 1000 )); then
        [[ -v limits[$path] ]] || return 0
        violation "$path" "$count lines, remove from long-files.txt"
    elif (( count > limit )); then
        violation "$path" "$count lines, limit $limit, split by meaning"
    elif (( count < limit )); then
        violation "$path" "$count lines, lower $limit in long-files.txt"
    fi
    unset 'limits[$path]'
}

# Batch reads and count the last line even without a final newline.
if (( ${#code[@]} )); then
    rg -aHc0 --include-zero '^' -- "${code[@]}" > "$scratch/counts" ||
        [[ $? == 1 ]]
    while IFS= read -r -d '' path && IFS= read -r count; do
        check_length "$path" "$count"
    done < "$scratch/counts"
fi
for path in "${!limits[@]}"; do
    violation "$path" 'no tracked code file, remove from long-files.txt'
done

if (( ${#production[@]} )); then
    # A test module shown inside a block comment or raw string can match.
    # These false alarms fail the check and name the file for inspection.
    pattern='^\s*#\s*\[\s*cfg\s*\(\s*test\s*\)\s*\]'
    pattern+='(?:\s|//[^\n]*|/\*(?:[^*]|\*+[^*/])*\*+/|#\[[^]]*\])*'
    pattern+='(?:pub(?:\s*\([^)]*\))?\s+)?mod\s+(?:r#)?\w+\s*\{'
    rg -Ul0 "$pattern" -- "${production[@]}" > "$scratch/modules" ||
        [[ $? == 1 ]]
    while IFS= read -r -d '' path; do
        if [[ ! -v inline[$path] ]]; then
            violation "$path" 'inline test module, move it to a test file'
        fi
        unset 'inline[$path]'
    done < "$scratch/modules"
fi
for path in "${!inline[@]}"; do
    violation "$path" 'no inline test module, remove from inline-tests.txt'
done
exit "$status"
