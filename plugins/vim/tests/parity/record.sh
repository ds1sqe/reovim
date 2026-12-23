#!/usr/bin/env bash
# laststatus=0 leaves 23 text rows, matching the Client region.
# What nvim does with a case: `out`, `exit` and `state` written beside
# its `in` and `keys`; `state` is the cursor as line:column:cell (the
# column in chars, the cell on the screen, all from 1), the unnamed
# register's type (v, V, ^V{width} or empty) and its bytes at exit.
# An optional `screen` records screenpos row:column for wrapped/gutter cases;
# source `state` remains unchanged. The native runner adds its bufferline.
# These flags are the definition of "what nvim does". A case may hold
# `in.NAME` beside `in`, another file the keys reach by that name
# (`:e other`, say); each is copied to `NAME` beside `file`, and after
# the run each `NAME` back out as `out.NAME`. A case that holds a
# `count` file gets nvim's own `searchcount()` at exit written back
# into it, as `current/total`. The keys of a case that holds a
# `typed` file, which says so, go through a terminal (needs tmux), with
# `<CR>` their only named key: nvim undoes a `:` line that `feedkeys` ran
# with another cursor than one a person typed.
#
#   plugins/vim/tests/parity/record.sh CASE...     directories
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")"

# The exit code of nvim in a terminal, its keys sent one at a time.
typed() {
    local work="$1" leave="$2" keys="${3//<CR>/$'\r'}" i
    local tmux=(tmux -L "record-$$" -f /dev/null)
    printf '%s\n' "$leave" >"$work/leave.vim"
    "${tmux[@]}" new-session -d -x 80 -y 24 -c "$work" "bash -c 'nvim \
        --clean -i NONE -n --cmd \"set laststatus=0\" -S leave.vim file; \
        echo \$? >code.new; mv code.new code'"
    sleep 1
    for ((i = 0; i < ${#keys}; i++)); do
        "${tmux[@]}" send-keys -l "${keys:i:1}"
        sleep 0.1
    done
    for ((i = 0; i < 100; i++)); do
        [[ -e "$work/code" ]] && break
        sleep 0.05
    done
    cat "$work/code"
}

for case in "$@"; do
    case="${case%/}"
    [[ -f "$case/in" && -f "$case/keys" ]] \
        || { echo "record.sh: $case needs in and keys" >&2; exit 1; }
    work="$(mktemp -d)"
    cp "$case/in" "$work/file"
    for extra in "$case"/in.*; do
        [[ -e "$extra" ]] || continue
        cp "$extra" "$work/${extra##*/in.}"
    done
    # The keys as a Vim string: `<` escaped, so `<Esc>` is `\<Esc>`.
    keys="$(sed 's/\\/\\\\/g; s/"/\\"/g; s/</\\</g' "$case/keys")"
    # The state at exit. Through --cmd: a -c before the feedkeys one
    # would leave the cursor at column 1, where nvim itself starts it
    # on the first non-blank.
    state="$work/state"
    # The cell the cursor is shown at: a tab's last, any other's first.
    cell="(strpart(getline('.'), col('.') - 1, 1) ==# \"\\t\" \
        ? virtcol('.', 1)[1] : virtcol('.', 1)[0])"
    leave="autocmd VimLeavePre * call writefile([line('.') . ':' \
        . charcol('.') . ':' . $cell, getregtype('\"')], '$state') \
        | call writefile(split(getreg('\"'), \"\\n\", 1), '$state', 'ab')"
    # Wrapped rows need the screen position in addition to source columns.
    if [[ -f "$case/screen" ]]; then
        leave="$leave | let g:p = screenpos(win_getid(), line('.'), col('.')) \
            | call writefile([g:p.row . ':' . g:p.col], '$work/screen')"
    fi
    # Which match the cursor is on, and of how many: no cap and no
    # timeout, so what it says is the whole text's.
    if [[ -f "$case/count" ]]; then
        leave="$leave | let g:n = \
            searchcount({'recompute':1,'maxcount':0,'timeout':0}) \
            | call writefile([g:n.current . '/' . g:n.total], \
            '$work/count')"
    fi
    if [[ -f "$case/typed" ]]; then
        code="$(typed "$work" "$leave" "$(<"$case/keys")")"
    else
        set +e
        (cd "$work" && nvim --headless --clean -i NONE -n file \
            --cmd "set laststatus=0" --cmd "$leave" \
            -c "call feedkeys(\"$keys\", 'tx')" -c 'cquit 2' 2>/dev/null)
        code=$?
        set -e
    fi
    if [[ "$code" == 2 ]]; then
        rm -rf "$work"
        echo "record.sh: $case did not quit; keys must end in a quit" >&2
        exit 1
    fi
    cp "$work/file" "$case/out"
    for extra in "$case"/in.*; do
        [[ -e "$extra" ]] || continue
        name="${extra##*/in.}"
        cp "$work/$name" "$case/out.$name"
    done
    cp "$state" "$case/state"
    if [[ -f "$case/screen" ]]; then
        cp "$work/screen" "$case/screen"
    fi
    if [[ -f "$case/count" ]]; then
        cp "$work/count" "$case/count"
    fi
    printf '%s\n' "$code" >"$case/exit"
    rm -rf "$work"
    printf 'record.sh: %s exit %s, %s bytes\n' "$case" "$code" \
        "$(wc -c <"$case/out")"
done
