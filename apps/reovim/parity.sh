#!/usr/bin/env bash
# The corpus through the binary in tmux: each case's keys typed into
# `reovim file`, then the file, the exit code and the screen cursor
# compared with what nvim recorded (`out`, `exit`, `state`). Needs
# tmux, no nvim. A case that holds a `count` and ends in a search's
# key must show `[current/total]` on the pane. The exit code is the
# number of cases that differ.
#
#   apps/reovim/parity.sh BINARY [CASE...]     default: every case
#   REOVIM_RUNS and REOVIM_DISK_SECONDS are told in disk-wait.sh.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."
source apps/reovim/disk-wait.sh
BIN="$(realpath "${1:-target/debug/reovim}")"
shift || true
CORPUS="${PARITY_CORPUS:-plugins/vim/tests/parity}"
DIR="$(mktemp -d "$RUNS/reovim-parity.XXXXXXXX")"
readonly BIN CORPUS DIR
TMUX=(tmux -L "reovim-parity-$$")
# Each case's editor listens; its socket goes here, not in the user's
# runtime directory.
export XDG_RUNTIME_DIR="$DIR/run"
mkdir -p "$DIR/config"
export XDG_CONFIG_HOME="$DIR/config"
export XDG_DATA_HOME="$DIR/data"
export XDG_CACHE_HOME="$DIR/cache"
mkdir -p "$DIR/config/reovim"
printf '"false" | put /self/pairs/pairs\n' > "$DIR/config/reovim/init"
printf '"0" | put /self/dev/display/0/options/scrollbar\n' \
    >> "$DIR/config/reovim/init"
printf 'set noindentguides norainbowbrackets nobreakindent showbreak=\n' \
    >> "$DIR/config/reovim/init"
# The session of the case under way, one per case on one server.
SESSION=""
# tmux kills the pane's shell, not the editor under it, so an editor
# that slept through its terminal going away would be left behind
# spinning. The socket names are per-pid but $BIN is not, so a stray
# editor is looked for by binary; check.sh runs the scripts serially.
cleanup() {
    local code=$? i
    tmux_gone
    for ((i = 0; i < 100; i++)); do
        pgrep -f "^$BIN( |\$)" >/dev/null || break
        sleep 0.01
    done
    if ((i == 100)); then
        printf 'parity.sh: an editor outlived the run\n' >&2
        code=1
    fi
    if [[ "$code" == 0 ]]; then
        rm -rf -- "$DIR"
    else
        printf 'parity.sh: what the run left is under %s\n' "$DIR" >&2
    fi
    exit "$code"
}
trap cleanup EXIT

# Wait up to two seconds for `pattern` on the pane.
shown() {
    local pattern="$1" i
    for ((i = 0; i < 400; i++)); do
        if "${TMUX[@]}" capture-pane -p -t "$SESSION" \
            | grep -q -- "$pattern"; then
            return
        fi
        sleep 0.005
    done
    return 1
}

# One key in Vim notation to tmux: a name, or a literal char.
send() {
    local key="$1"
    case "$key" in
        '<Esc>') "${TMUX[@]}" send-keys -t "$SESSION" Escape; sleep 0.02 ;;
        '<CR>') "${TMUX[@]}" send-keys -t "$SESSION" Enter ;;
        '<BS>') "${TMUX[@]}" send-keys -t "$SESSION" BSpace ;;
        '<Tab>') "${TMUX[@]}" send-keys -t "$SESSION" Tab ;;
        '<Left>' | '<Right>' | '<Up>' | '<Down>' | '<Home>' | '<End>')
            "${TMUX[@]}" send-keys -t "$SESSION" "${key:1:-1}" ;;
        '<C-'?'>') "${TMUX[@]}" send-keys -t "$SESSION" "C-${key:3:1}" ;;
        '<M-'?'>') "${TMUX[@]}" send-keys -t "$SESSION" "M-${key:3:1}" ;;
        '<lt>') "${TMUX[@]}" send-keys -t "$SESSION" -l '<' ;;
        *) "${TMUX[@]}" send-keys -t "$SESSION" -l "$key" ;;
    esac
}

# The keys of `text`, one per line: `<Name>` or a char.
tokens() {
    local text="$1"
    while [[ -n "$text" ]]; do
        if [[ "$text" == '<'* && "$text" == *'>'* ]]; then
            printf '%s\n' "${text%%>*}>"
            text="${text#*>}"
        else
            printf '%s\n' "${text:0:1}"
            text="${text:1}"
        fi
    done
}

# Whether the editor has no save under way, or cannot be asked: what it
# answered is in `SAVING`, empty then.
SAVING=
idle() {
    SAVING="$("$BIN" cli cat /session/1/client/1/self/vim/saving \
        | tr -d '\0')" || SAVING=""
    [[ "$SAVING" != *running* ]]
}

# Whether `keys` ends in a key that lands a search, and so leaves the
# count on the row: the row goes at the next key, so no other case can
# be read for one.
ends_in_search() {
    case "$1" in
        *'<CR>' | *n | *N | *'*' | *'#') return 0 ;;
    esac
    return 1
}

# A typed line may finish after the input write. Await the recorded cursor
# and confirm it remains there; a mismatch still reports the actual value.
cursor() {
    local wanted="$1" actual="" i
    sleep 0.05
    for ((i = 0; i < 400; i++)); do
        actual="$("${TMUX[@]}" display -p -t "$SESSION" \
            '#{cursor_y} #{cursor_x}')"
        if [[ "$actual" == "$wanted" ]]; then
            sleep 0.05
            actual="$("${TMUX[@]}" display -p -t "$SESSION" \
                '#{cursor_y} #{cursor_x}')"
            [[ "$actual" == "$wanted" ]] && break
        fi
        sleep 0.005
    done
    printf '%s\n' "$actual"
}

run_case() {
    local case="$1" name work keys quit token extra
    name="$(basename "$case")"
    work="$DIR/$name"
    mkdir -p "$work"
    cp "$case/in" "$work/file"
    for extra in "$case"/in.*; do
        [[ -e "$extra" ]] || continue
        cp "$extra" "$work/${extra##*/in.}"
    done
    keys="$(tr -d '\n' <"$case/keys")"
    # The keys end in a quit; the cursor is read before it.
    for quit in ':wq<CR>' ':q!<CR>' ':q<CR>' ':x<CR>' ':cq<CR>' 'ZZ' 'ZQ' \
        ':qa!<CR>' ':wqa<CR>'; do
        [[ "$keys" == *"$quit" ]] && break
        quit=""
    done
    [[ -n "$quit" ]] || { echo "$name: keys do not end in a quit"; return 1; }
    keys="${keys%"$quit"}"
    SESSION="$name"
    # bash, not the login shell, so `$?` reads the same everywhere.
    # Keep the corpus's 23 editing rows after adding the bufferline.
    "${TMUX[@]}" new-session -d -s "$SESSION" -x 80 -y 25 -c "$work" \
        bash -c "$BIN file; echo \$? > '$work/exit'; sleep 1"
    shown 'file  [0-9]*:[0-9]*  r[0-9]*' \
        || { echo "$name: no frame"; return 1; }
    local run=""
    while IFS= read -r token; do
        if [[ ${#token} -eq 1 ]]; then
            run+="$token"
            continue
        fi
        [[ -z "$run" ]] || "${TMUX[@]}" send-keys -t "$SESSION" -l "$run"
        run=""
        send "$token"
    done < <(tokens "$keys")
    [[ -z "$run" ]] || "${TMUX[@]}" send-keys -t "$SESSION" -l "$run"
    local at line vcol expect
    IFS=: read -r line _ vcol <"$case/state"
    # The bufferline owns terminal row zero; source coordinates stay nvim's.
    expect="$line $((vcol - 1))"
    if [[ -f "$case/screen" ]]; then
        IFS=: read -r line vcol <"$case/screen"
        expect="$line $((vcol - 1))"
    fi
    at="$(cursor "$expect")"
    # What nvim recorded is a forced quit after the save the keys before
    # it began. Typed during that save, this one may never leave: the wait
    # hides that defect, and goes once it is mended.
    local limit="$DISK_SECONDS"
    case "$quit" in
        *'!'* | ':cq<CR>' | 'ZQ')
            on_disk idle || { echo "$name: still writing"; return 1; }
            [[ -n "$SAVING" ]] \
                || { echo "$name: cannot tell whether it saves"; return 1; }
            limit="$QUIT_SECONDS" ;;
        ':q<CR>') [[ "$keys" == *:*w* || "$keys" == *:up* ]] \
            || limit="$QUIT_SECONDS" ;;
    esac
    # The count the row shows, read before the quit takes it: nvim's
    # own `searchcount()`, recorded beside the case.
    local count="" row=""
    [[ -f "$case/count" ]] && count="$(cat "$case/count")"
    if [[ -n "$count" && "$count" != "0/0" ]] && ends_in_search "$keys"; then
        shown "\[$count\]" || row="count($count not shown)"
    fi
    while IFS= read -r token; do send "$token"; done < <(tokens "$quit")
    within "$limit" test -s "$work/exit" \
        || { echo "$name: did not exit"; return 1; }
    local code
    code="$(cat "$work/exit")"
    local bad=""
    cmp -s "$work/file" "$case/out" || bad+=" file"
    for extra in "$case"/in.*; do
        [[ -e "$extra" ]] || continue
        extra="${extra##*/in.}"
        cmp -s "$work/$extra" "$case/out.$extra" || bad+=" $extra"
    done
    [[ "$code" == "$(cat "$case/exit")" ]] || bad+=" exit($code)"
    [[ "$at" == "$expect" ]] || bad+=" cursor($at, nvim $expect)"
    [[ -z "$row" ]] || bad+=" $row"
    [[ -z "$bad" ]] || { echo "$name:$bad"; return 1; }
}

failed=0
[[ $# -gt 0 ]] || set -- "$CORPUS"/*/
for case in "$@"; do
    case="${case%/}"
    [[ -d "$case" ]] || case="$CORPUS/$case"
    run_case "$case" || {
        work="$DIR/${case##*/}"
        "${TMUX[@]}" capture-pane -e -p -t "$SESSION" \
            > "$work/failed.ansi" 2>&1 || true
        {
            "${TMUX[@]}" display-message -p -t "$SESSION" \
                'pid=#{pane_pid} dead=#{pane_dead} status=#{pane_dead_status}' \
                || true
            pids="$(pgrep -d, -f "^$BIN( |\$)" || true)"
            if [[ -n "$pids" ]]; then
                ps -L -p "$pids" -o pid,ppid,tid,stat,wchan:40,args || true
            fi
        } > "$work/failed.state" 2>&1 || true
        failed=$((failed + 1))
    }
done
total="$(ls -d "$CORPUS"/*/ | wc -l)"
printf 'parity.sh: %s of %s cases differ from nvim\n' "$failed" "$total"
exit "$failed"
