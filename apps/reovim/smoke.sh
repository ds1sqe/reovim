#!/usr/bin/env bash
# The editor role, checked the only way it can be: the real binary in a
# terminal, run by the programs that read $EDITOR. Needs tmux, git and
# the pinned syntax payload/parsers installed by scripts/check.sh.
#
#   apps/reovim/smoke.sh [BINARY]     default target/debug/reovim
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."
BIN="$(realpath "${1:-target/debug/reovim}")"
DIR="$(mktemp -d /tmp/reovim-smoke.XXXXXXXX)"
ROOT="$PWD"
GAME_SOURCE="$PWD/plugins/tetromino/tetromino.fipe"
readonly BIN DIR GAME_SOURCE ROOT
TMUX=(tmux -L "reovim-smoke-$$")
# The editor's socket goes under the run's own runtime directory. The
# Wayland socket lives under the real one, so `wl-copy` is told where
# it is by its absolute path before the directory moves.
if [[ -n "${WAYLAND_DISPLAY-}" && "$WAYLAND_DISPLAY" != /* ]]; then
    runtime="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"
    export WAYLAND_DISPLAY="$runtime/$WAYLAND_DISPLAY"
fi
export XDG_RUNTIME_DIR="$DIR/run"
# The screens compared below are colored ones; a NO_COLOR inherited
# from the caller would turn the viewer's off and not the editor's.
unset NO_COLOR
mkdir -p "$DIR/config"
export XDG_CONFIG_HOME="$DIR/config"
export XDG_DATA_HOME="$DIR/data"
export XDG_CACHE_HOME="$DIR/cache"
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
export GIT_AUTHOR_NAME=smoke GIT_AUTHOR_EMAIL=smoke@reovim
export GIT_COMMITTER_NAME=smoke GIT_COMMITTER_EMAIL=smoke@reovim
export GIT_EDITOR="$BIN" GIT_SEQUENCE_EDITOR="$BIN"
# tmux kills the pane's shell, not the editor under it, so an editor
# that slept through its terminal going away would be left behind
# spinning. The socket names are per-pid but $BIN is not, so a stray
# editor is looked for by binary; check.sh runs the scripts serially.
#
# A run that failed is read from what it left: the panes are gone with
# the server, but $DIR keeps the repository, the files written and each
# pane's exit code, and the way out says where it is. A clean run
# leaves neither the server nor the directory.
cleanup() {
    local code=$? i
    if [[ -n "${PROXY_PID:-}" ]]; then
        kill "$PROXY_PID" 2>/dev/null || true
        wait "$PROXY_PID" 2>/dev/null || true
    fi
    if [[ -n "${SERVER_PID:-}" ]]; then
        kill "$SERVER_PID" 2>/dev/null || true
        wait "$SERVER_PID" 2>/dev/null || true
    fi
    if [[ -n "${SUSPENDED_PID:-}" ]]; then
        kill -CONT "$SUSPENDED_PID" 2>/dev/null || true
    fi
    "${TMUX[@]}" kill-server 2>/dev/null || true
    if [[ "$code" == 0 ]]; then
        rm -rf -- "$DIR"
    else
        printf 'smoke.sh: what the run left is under %s\n' "$DIR" >&2
    fi
    for ((i = 0; i < 100; i++)); do
        pgrep -f "^$BIN( |\$)" >/dev/null || exit "$code"
        sleep 0.01
    done
    printf 'smoke.sh: an editor outlived the run\n' >&2
    exit 1
}
trap cleanup EXIT
trap 'exit 1' INT TERM

fail() {
    printf 'smoke.sh: %s\n' "$1" >&2
    exit 1
}

# The default role must not depend on a desktop selection owner. These
# executables still exercise the declared, asynchronous process path.
case "${REOVIM_SMOKE_DESKTOP_CLIPBOARD:-0}" in
    0)
        mkdir -p "$DIR/clipboard-tools"
        cat > "$DIR/clipboard-tools/wl-copy" <<'EOF'
#!/bin/sh
set -eu
runtime="${XDG_RUNTIME_DIR:?}"
mkdir -p "$runtime"
pending="$runtime/clipboard-$$"
cat > "$pending"
mv "$pending" "$runtime/clipboard"
EOF
        cat > "$DIR/clipboard-tools/wl-paste" <<'EOF'
#!/bin/sh
set -eu
cat "${XDG_RUNTIME_DIR:?}/clipboard"
EOF
        chmod +x "$DIR/clipboard-tools/wl-copy" \
            "$DIR/clipboard-tools/wl-paste"
        export PATH="$DIR/clipboard-tools:$PATH"
        printf 'smoke.sh: isolated clipboard process fixtures\n'
        ;;
    1)
        printf 'smoke.sh: manual desktop clipboard check enabled\n'
        ;;
    *) fail "REOVIM_SMOKE_DESKTOP_CLIPBOARD must be 0 or 1" ;;
esac

# A pane running `command` in `dir`, sized `cols`x`rows`; its exit code
# lands in `$DIR/exit-$name`.
sized() {
    local name="$1" dir="$2" cols="$3" rows="$4" command="$5"
    # tmux runs the pane's command under the login shell, which may
    # not read `$?` as sh does; bash runs it the same way everywhere.
    "${TMUX[@]}" new-session -d -s "$name" -x "$cols" -y "$rows" -c "$dir" \
        bash -c "$command; echo \$? > '$DIR/exit-$name'; sleep 30"
}

# A pane running `command` in `dir`, at 80x24; its exit code lands in
# `$DIR/exit-$name`.
start() {
    sized "$1" "$2" 80 24 "$3"
}

# Wait for `pattern`; a third argument of bottom selects the prompt row.
shown() {
    local name="$1" pattern="$2" row="${3:-all}" i text
    for ((i = 0; i < 2000; i++)); do
        text="$("${TMUX[@]}" capture-pane -p -t "$name")"
        if [[ "$row" == bottom ]]; then
            text="$(tail -n 1 <<< "$text")"
        fi
        if grep -q -- "$pattern" <<< "$text"
        then
            return
        fi
        sleep 0.001
    done
    "${TMUX[@]}" capture-pane -e -p -t "$name" > "$DIR/$name-failed.ansi"
    fail "$name never showed $pattern"
}

# Keys one at a time, as a person types them: an Esc that arrives in
# the same read as the next key would be an escape sequence.
keys() {
    local name="$1" key
    shift
    for key in "$@"; do
        "${TMUX[@]}" send-keys -t "$name" "$key"
        sleep 0.02
    done
}

# The exit code of the pane `name`, once it has ended, into `ENDED`. A
# `fail` inside a `$(ended ...)` would end the substitution alone and
# leave the empty string behind, which every caller read as a code, so
# the code is handed back in a variable and read from there.
ENDED=
ended() {
    local name="$1" i pids
    for ((i = 0; i < 200; i++)); do
        if [[ -s "$DIR/exit-$name" ]]; then
            ENDED="$(cat "$DIR/exit-$name")"
            return
        fi
        sleep 0.01
    done
    "${TMUX[@]}" capture-pane -e -p -t "$name" \
        > "$DIR/$name-failed.ansi" 2>&1 || true
    {
        "${TMUX[@]}" display-message -p -t "$name" \
            'pid=#{pane_pid} dead=#{pane_dead} status=#{pane_dead_status}' \
            || true
        pids="$(pgrep -d, -f "^$BIN( |\$)" || true)"
        if [[ -n "$pids" ]]; then
            ps -L -p "$pids" -o pid,ppid,tid,stat,wchan:40,args || true
        fi
    } > "$DIR/$name-failed.state" 2>&1 || true
    fail "$name did not end"
}

# The editor holds the pane; the status row says which file. A line, a
# column and a revision are each at least one digit: `[0-9]*` alone is
# a row with none of them.
editing() {
    shown "$1" "$2  [0-9][0-9]*:[0-9][0-9]*  r[0-9][0-9]*"
}

# How many sockets the runtime directory holds. A directory that is not
# there holds no answer at all, which is not none; the caller says what
# that is worth.
sockets() {
    local names
    names="$(ls -- "$XDG_RUNTIME_DIR")" || return 1
    grep -c '\.sock$' <<< "$names" || true
}

# `value` into the rd `target`. Bytes typed into an rd have one
# spelling in the shell, a run's output through `>`, so the value goes
# to a file on disk first and `cat` of that file writes it; the editor
# boots fs at `/`, so the file is under the run's directory there.
VALUE="/module/fs/root$DIR/value"
readonly VALUE
poured() {
    local target="$1" value="$2"
    printf '%s' "$value" > "$DIR/value"
    "$BIN" cli cat "$VALUE" '|' put "$target"
}

# Wait up to two seconds for `file` to hold `want`, which is how a
# redirect's target is read while the run that writes it is still going.
holds() {
    local file="$1" want="$2" i
    for ((i = 0; i < 200; i++)); do
        [[ "$(cat "$file")" == "$want" ]] && return
        sleep 0.01
    done
    fail "$file holds $(cat "$file"), not $want"
}

# What `/session` holds, once it holds `wanted` Sessions or two seconds
# have gone. A link's end reaches the editor a moment after the cli
# process that held it is done, so the listing is asked for again.
sessions() {
    local wanted="$1" i listed
    for ((i = 0; i < 200; i++)); do
        listed="$("$BIN" cli ls /session)"
        [[ "$(wc -l <<< "$listed")" == "$wanted" ]] && break
        sleep 0.01
    done
    printf '%s\n' "$listed"
}

# --- a repository, a commit message written and one aborted ---------
git init -q "$DIR/repo"
cd "$DIR/repo"
echo one > a
git add a
git commit -q -m first
echo two > a
git add a

start commit "$DIR/repo" "git commit"
editing commit COMMIT_EDITMSG
# "the second" typed, `dw` takes "the ", `yyp` and `.` make three lines,
# `dd` takes one back: a two-line message.
keys commit i "the second" Escape 0 d w y y p . d d : w q Enter
ended commit
[[ "$ENDED" == 0 ]] || fail "git commit failed"
[[ "$(git log -1 --format=%B)" == $'second\nsecond' ]] \
    || fail "message not used: $(git log -1 --format=%B)"

echo three > a
git add a
head="$(git rev-parse HEAD)"
start abort "$DIR/repo" "git commit"
editing abort COMMIT_EDITMSG
keys abort i "third" Escape : c q Enter
ended abort
[[ "$ENDED" != 0 ]] || fail "git commit went on after :cq"
[[ "$(git rev-parse HEAD)" == "$head" ]] || fail "abort committed"

# --- a rebase todo: pick made reword, then the new message ----------
git commit -q -m third
start rebase "$DIR/repo" "git rebase -i HEAD~1"
editing rebase git-rebase-todo
keys rebase x x x x i "reword" Escape : w q Enter
editing rebase COMMIT_EDITMSG
keys rebase : s / t h i r d / r e w o r d e d " " t h i r d / Enter Z Z
ended rebase
[[ "$ENDED" == 0 ]] || fail "rebase failed"
[[ "$(git log -1 --format=%s)" == "reworded third" ]] \
    || fail "reword not used: $(git log -1 --format=%s)"

# --- a new file by absolute path, absent until saved; two at once ---
# A name that is not on disk is no rd: the editor opens a Buffer over
# nothing that keeps the name and says so on the first frame, as nvim
# does, and the first write makes the file.
mkdir "$DIR/new"
start new "$DIR" "$BIN $DIR/new/note"
shown new '"new/note" \[New\]' bottom
editing new note

# dmesg reads the editor's log as the real one does: a stamp on every
# line and the line the editor wrote where it listens; nothing at err
# on a clean run. Then one follows in a pane, and sees what arrives
# while it runs: a connect of its own, and an entry a later cli writes
# with printk's `<4>` in front. SIGINT, which is what Ctrl-C makes on
# a cooked terminal, ends it with exit 0; the pane's own shell is not
# in a job of its own, so the signal is sent to the cli alone.
said="$("$BIN" cli dmesg)"
[[ "$said" == "["* ]] || fail "dmesg has no stamp: $said"
[[ "$said" == *"listen $XDG_RUNTIME_DIR/reovim.sock"* ]] \
    || fail "dmesg does not say where the editor listens: $said"
# An empty answer is only empty where the run that gave it went well:
# a cli that died says nothing either.
said="$("$BIN" cli dmesg -l err)" && code=0 || code=$?
[[ "$code" == 0 ]] || fail "dmesg -l err exits $code"
[[ -z "$said" ]] || fail "dmesg -l err is not empty: $said"
start follow "$DIR" "$BIN cli dmesg_follow"
shown follow 'connect session='
poured /sys/log '<4>smoke-follows' >/dev/null
shown follow 'smoke-follows'
pkill -INT -f "^$BIN cli dmesg_follow\$"
ended follow
[[ "$ENDED" == 0 ]] || fail "dmesg_follow did not end on SIGINT"

# A redirect belongs to the run and not to its first batch: a follower
# through pour goes on writing into the target for as long as it runs, so
# the file holds what came after the first read too.
printf 'first\n' > "$DIR/tail"
: > "$DIR/poured"
tailed="/module/fs/root$DIR/tail"
start pours "$DIR" "$BIN cli follow $tailed '|' pour /module/fs/root$DIR/poured"
holds "$DIR/poured" first
"$BIN" cli -c "\"second\" | append $tailed" >/dev/null
holds "$DIR/poured" $'first\nsecond'
pkill -INT -f "^$BIN cli follow $tailed \| pour /module/fs/root$DIR/poured\$"
ended pours
[[ "$ENDED" == 0 ]] || fail "the follower did not end on SIGINT"

# The cli as a shell in a terminal of its own: the prompt says where
# the line stands, `cd` moves it, a listing comes from there, and
# Ctrl-D on an empty line ends the session.
start shell "$DIR" "$BIN cli"
shown shell '^/ >'
keys shell c d " " / m o d u l e Enter
shown shell '^/module >'
keys shell l s Enter
shown shell 'coreutils  elf  fs  git  hex  search  spell  sysutils  text'
# `|` puts one run's output into the next run's input; every stage but
# the last writes for no screen, so `grep` matches a name and no escape.
keys shell l s " " "|" " " g r e p " " '"' t e x t '"' Enter
shown shell '^text$'
keys shell p w d Enter
shown shell '^/module$'
keys shell C-d
ended shell
[[ "$ENDED" == 0 ]] || fail "Ctrl-D did not end the cli"

start other "$DIR/new" "$BIN ../other"
editing other other
# The first editor has the default socket, the second one of its own;
# the cli reaches the first and finds the tui that holds its terminal.
open="$(sockets)" || fail "$XDG_RUNTIME_DIR is not there"
[[ "$open" == 2 ]] || fail "two editors have $open sockets"
[[ "$("$BIN" cli ls -a /session/1/client)" == *" 1" ]] \
    || fail "the running editor has no client rd 1"
# What this Client serves is `ls /self/dev` inside it, `/self` being
# on the wire since 05.1; the cell a second Client would read a
# capability from holds nothing, nothing writing it since the same
# minor deleted `Client::capability`.
serves="$("$BIN" cli cat /session/1/client/1/capability)"
[[ -z "$serves" ]] || fail "the running editor's client serves $serves"
# What the link has carried is the Client's own to know, and `link` is
# the five numbers a person reads it as, made at the read: labelled
# text, as `/sys/info/mem`'s three are.
link=/session/1/client/1/self/dev/link
labels="$("$BIN" cli cat $link | awk '{ print $1 }' | tr '\n' ' ')"
[[ "$labels" == "messages bytes_out bytes_in last_us worst_us " ]] \
    || fail "$link says $labels"
carried() {
    "$BIN" cli cat $link | awk '$1 == "messages" { print $2 }'
}
first="$(carried)"
[[ "$first" -gt 0 ]] || fail "the editor's link has carried $first messages"
# A second later it is higher, and by no more than a second of them:
# the editor is idle, so what moves it is the tick's own `Since` and
# the serving of these two reads.
sleep 1
second="$(carried)"
printf 'smoke.sh: idle second %s messages\n' "$((second - first))"
[[ "$second" -gt "$first" ]] \
    || fail "an idle editor's link stood still at $first"
[[ "$((second - first))" -lt 200 ]] \
    || fail "an idle second cost $((second - first)) messages"
# A line that cannot run: one line on stderr, naming the Driver and the
# target, and the declared host-fault tier 2.
fault_prefix='reovim: /self/term [line '
said="$("$BIN" cli cat /session 2>&1 >/dev/null)" && code=0 || code=$?
[[ "$said" == "$fault_prefix"*']: host: coreutils.cat: Unsupported' ]] \
    || fail "a Container read says: $said"
[[ "$code" == 2 ]] || fail "a Container read exits $code"
# Every cli run above made a Session of its own and took it away with
# it; what `/session` holds is the editor's, 1, and the one the cli
# doing the listing stands in.
listed="$(sessions 2)"
[[ "$(wc -l <<< "$listed")" == 2 && "$listed" == $'1\n'* ]] \
    || fail "the cli runs left /session holding $(tr '\n' ' ' <<< "$listed")"

# The log level is the Kernel's mode, printk's console_loglevel made
# the ring's own: at `debug` it keeps a trace of every op and the pair
# it stamps around each `call`, with what the round trip took. `dmesg`
# says the rd as a path and the api and the method by name, from the
# tree and the declarations, since the Kernel writes only numbers.
[[ "$("$BIN" cli cat /sys/loglevel)" == info ]] \
    || fail "the level at boot is $("$BIN" cli cat /sys/loglevel)"
said="$(poured /sys/loglevel loud 2>&1 >/dev/null)" && code=0 || code=$?
[[ "$said" == "$fault_prefix"*']: host: coreutils.put: Invalid' ]] \
    || fail "a token that is not a level says: $said"
[[ "$code" == 2 ]] || fail "a token that is not a level exits $code"
poured /sys/loglevel debug > /dev/null

# The keys below go into the draft this Client holds and cost no call
# at all; the Esc flushes them as one `replace_many`, and the trace
# holds that one.
keys new i "fresh" Escape : q Enter
shown new "E37: No write since last change"
said="$("$BIN" cli dmesg -d -l debug)"
poured /sys/loglevel 6 > /dev/null
[[ "$("$BIN" cli cat /sys/loglevel)" == info ]] \
    || fail "the level written as 6 does not read back as info"
grep -qE '^\[ *[0-9]+\.[0-9]{6} < *[0-9]+\.[0-9]{6}>\] ' <<< "$said" \
    || fail "dmesg -d says no delta: $(head -1 <<< "$said")"
grep -q 'call rd=/module/text/.* api=text method=replace_many dispatch' \
    <<< "$said" \
    || fail "the call pair is not in words: $(grep -m1 'call ' <<< "$said")"
round='api=text method=replace_many reply took=[0-9.]+[^ ]*s heap='
grep -qE "$round[-+][0-9]+$" <<< "$said" \
    || fail "the reply says no round trip: $(grep -m1 reply <<< "$said")"
# No read of the Buffer crosses any more, the draft being the Client's:
# the op the trace holds is the flush's own call.
grep -q 'op=call caller=' <<< "$said" || fail "no op is traced at debug"
[[ "$said" != *"rd=/sys/log"* ]] || fail "the log traced its own reading"
# Nothing crosses while nobody reads: the keys above are a Client's own
# editing, and with no remote watching, no op was asked of it at all.
[[ "$said" != *"serve token="* ]] || fail "the editor served an op unasked"
# Back at `info`, an op that would have been traced adds nothing.
count="$("$BIN" cli dmesg -l debug | wc -l)"
"$BIN" cli ls /module > /dev/null
[[ "$("$BIN" cli dmesg -l debug | wc -l)" == "$count" ]] \
    || fail "the trace goes on after the level says info"

# --- a remote watch on a cell of this Client's own ------------------
# The running editor is the Client on the default socket, so a `watch`
# from outside stands on a mirrored rd of its `/self`. What counts the
# watch is the Kernel's own table: the handle the proxy opened at the
# Client is the Client's and is counted nowhere, so the number moves by
# one and comes back. The pane ends with C-c, as the dmesg follower
# above does.
watched=/session/1/client/1/self/dev/buffers/0
watchers="$("$BIN" cli cat /sys/info/watchers)"
counted() {
    local i
    for ((i = 0; i < 400; i++)); do
        [[ "$("$BIN" cli cat /sys/info/watchers)" == "$1" ]] && return
        sleep 0.01
    done
    fail "/sys/info/watchers is $("$BIN" cli cat /sys/info/watchers), not $1"
}
start told "$DIR" "$BIN cli watch $watched"
counted "$((watchers + 1))"
# One `Modify` a change of the draft; the change is taken back, so the
# file this editor writes below is what it was.
keys new x u
shown told 'Modify'
pkill -INT -f "^$BIN cli watch $watched\$"
ended told
[[ "$ENDED" == 0 ]] || fail "the watcher did not end on SIGINT"
counted "$watchers"

# --- a screen read and a keyboard typed from another terminal -------
# The tui writes what it drew into `display/0/text`, so a cli in
# another terminal prints that Client's screen: the pane itself, less
# the cursor line the capture ends with. `keys` types a whole notation
# into that Client's keyboard in one write, which is one tick and not
# seven.
screen=/session/1/client/1/self/dev/display/0
board=/session/1/client/1/self/dev/input/keyboard
captured() {
    # tmux omits trailing blank cells, including painted region padding.
    "$BIN" cli capture "$screen/text" | head -n -1 | sed 's/ *$//'
}
# `info/rows` is the whole terminal, not the region: the pane's own
# height, as tmux counts it.
rows_match() {
    local want got
    want="$("${TMUX[@]}" display -p -t new '#{pane_height}')"
    got="$("$BIN" cli cat "$screen/info/rows")"
    [[ "$got" == "$want" ]] || fail "display rows is $got, not the pane's $want"
}
capture_matches_pane() {
    local editor pane
    editor="$(captured)"
    pane="$("${TMUX[@]}" capture-pane -p -t new)"
    [[ "$editor" == "$pane" ]] || fail "capture:
$editor
tmux pane:
$pane"
}
shown new '^note  1:5  r[0-9][0-9]*\[+\] All *$' bottom
capture_matches_pane
rows_match
"$BIN" cli -c "keys \"$board\" \"ihello<Esc>\""
shown new hello
capture_matches_pane
# `<Space>` in the notation is a space. What `M-x` does is the bind
# journey's, below: it must be the terminal that gives ALT and the
# char in one read, which `keys` cannot.
"$BIN" cli -c "keys \"$board\" \"ia<Space>b<Esc>\""
shown new 'a b'
"$BIN" cli -c "keys \"$board\" \"u\""
# One `u` takes the whole insert back, an insert being one revision, so
# the file this editor writes below is what it was.
"$BIN" cli -c "keys \"$board\" \"u\""
for ((i = 0; i < 200; i++)); do
    [[ "$(captured)" == *hello* ]] || break
    sleep 0.01
done
[[ "$(captured)" != *hello* ]] || fail "the undo did not reach the tui"
"$BIN" cli stat /bin/keys \
    | grep -q '1 value({surface:.*target:.*notation:' \
    || fail "keys' value takes: $("$BIN" cli stat /bin/keys)"

# --- the window resized, with no key typed ---------------------------
# A resize is a reason to draw: nothing is typed here, and the frame
# that follows is the new shape's, so the status row is on the pane's
# last row again and `display` is the pane again. Smaller, then back.
resized() {
    local rows="$1" i last
    "${TMUX[@]}" resize-window -t new -x 80 -y "$rows"
    for ((i = 0; i < 200; i++)); do
        last="$("${TMUX[@]}" capture-pane -p -t new | tail -n 1)"
        if grep -q 'note  [0-9][0-9]*:[0-9][0-9]*  r[0-9][0-9]*' \
            <<< "$last"
        then
            return
        fi
        sleep 0.01
    done
    fail "at $rows rows the pane's last row is '$last', not the status"
}
resized 12
[[ "$(captured)" == "$("${TMUX[@]}" capture-pane -p -t new)" ]] \
    || fail "the capture after the resize is not the pane: $(captured)"
rows_match
resized 24
rows_match

# --- a selection and a search match, painted as SGR -------------------
# 08.1: the display holds looks and `capture` writes them. `--color` on
# the cli is the shell's one fact; plain and painted read the same
# runs, so a colored capture and the plain pane agree once stripped.
painted() {
    "$BIN" cli --color capture "$screen/text" | head -n -1
}
keys new v i w
[[ "$(painted)" == *$'\x1b[48;2;79;82;88mfresh\x1b[0m'* ]] \
    || fail "a selection lacks its captured background: $(painted)"
[[ "$(captured)" == "$("${TMUX[@]}" capture-pane -p -t new)" ]] \
    || fail "a selection changes the plain capture: $(captured)"
keys new Escape
keys new : s e t " " h l s Enter
keys new / f r e s h Enter
[[ "$(painted)" == *$'\x1b[38;2;238;241;248;48;2;107;83;0mfresh\x1b[0m'* ]] \
    || fail "a search match lacks its captured colours: $(painted)"
[[ "$(captured)" == "$("${TMUX[@]}" capture-pane -p -t new)" ]] \
    || fail "a search match changes the plain capture: $(captured)"

# What anybody outside sees of Vim's search: the cell names the view
# it holds open, and that view stands under the Client's own
# `/self/search`, where Chrome finds its `progress`.
held="$("$BIN" cli cat /session/1/client/1/self/vim/search \
    | od -An -tu8 | tr -d ' \n')"
[[ -n "$held" && "$held" != 18446744073709551615 ]] \
    || fail "self/vim/search names no view: ${held:-nothing}"
sought="$("$BIN" cli ls /session/1/client/1/self/search)"
[[ "$sought" == *open* ]] || fail "self/search lists no open: $sought"
[[ "$(wc -l <<< "$sought")" -ge 2 ]] \
    || fail "self/search names no view: $sought"
keys new : n o h Enter

# --- the match follows the pattern as it is typed --------------------
# Incremental search is always on: the entry the line has found so far
# is marked whatever `hlsearch` and `:noh` say. The window previews
# its cursor there while the terminal caret stays in the minibuffer;
# Esc puts the cursor back where the line was opened.
at() {
    local position
    position="$("${TMUX[@]}" display -p -t new '#{cursor_x},#{cursor_y}')"
    # Compare source rows, below the one-row bufferline.
    printf '%s,%s\n' "${position%,*}" "$(( ${position#*,} - 1 ))"
}
keys new : s e t " " n o h l s Enter
keys new '$'
was="$(at)"
[[ "$was" != 0,0 ]] || fail "the cursor is at the match before the line"
keys new / f r
[[ "$(painted)" == *$'\x1b[38;2;238;241;248;48;2;107;83;0mfr\x1b[0m'* ]] \
    || fail "the typed pattern lacks its captured colours: $(painted)"
keys new e s h
[[ "$(painted)" == *$'\x1b[38;2;238;241;248;48;2;107;83;0mfresh\x1b[0m'* ]] \
    || fail "the extended pattern lacks its captured colours: $(painted)"
preview="$("$BIN" cli cat /session/1/client/1/self/dev/windows/0/view \
    | od -An -j16 -N8 -tu8 | tr -d ' \n')"
[[ "$preview" == 0 ]] || fail "the preview cursor is not on the match: $preview"
[[ "$(at)" == 6,22 ]] || fail "the caret is not in the minibuffer: $(at)"
shown new '^/fresh$' bottom
keys new Escape
[[ "$(at)" == "$was" ]] || fail "the cursor did not come back: $(at)"
[[ "$(painted)" != *$'48;2;107;83;0m'* ]] || fail "a mark outlived the line"

# --- 08.2: `reovim view`, the reader that knows it shows a display ---
# `screen` still names `new`'s own display, at 80x24 with "fresh" its
# whole text. tmux trims a captured row's own trailing spaces, so a
# view row is trimmed the same way before it is held to `new`'s; a
# fixed `·` suffix is stripped whole rather than sliced by index, so
# neither depends on bash's own byte-or-char reading of a multibyte
# row.
DOT='·'
rtrim() {
    local s="$1"
    printf '%s' "${s%"${s##*[![:space:]]}"}"
}
dots() {
    local n="$1" out="" j
    for ((j = 0; j < n; j++)); do out+="$DOT"; done
    printf '%s' "$out"
}

# 100x30 on 80x24: the first 24 rows, cut at 80 cells, are `new`'s own
# rows, twenty `·` past them; six more rows are a hundred `·` each.
# Sized at 80x24 first and resized after, so this is `view`'s own
# resize and not merely the size it opened at.
sized viewbig "$DIR" 80 24 "$BIN view $screen"
shown viewbig fresh
"${TMUX[@]}" resize-window -t viewbig -x 100 -y 30
for ((i = 0; i < 200; i++)); do
    "${TMUX[@]}" capture-pane -p -t viewbig | grep -qF "$DOT" && break
    sleep 0.01
done
readarray -t viewed < <("${TMUX[@]}" capture-pane -p -t viewbig)
readarray -t edited < <("${TMUX[@]}" capture-pane -p -t new)
[[ "${#viewed[@]}" == 30 ]] \
    || fail "a 100x30 view has ${#viewed[@]} rows, not 30"
fill20="$(dots 20)"
for ((i = 0; i < 24; i++)); do
    content="${viewed[i]%"$fill20"}"
    [[ "$content" != "${viewed[i]}" ]] \
        || fail "viewbig row $i has no twenty $DOT fill: ${viewed[i]}"
    [[ "$(rtrim "$content")" == "${edited[i]}" ]] \
        || fail "viewbig row $i is not new's own row: ${viewed[i]}"
done
fill100="$(dots 100)"
for ((i = 24; i < 30; i++)); do
    [[ "${viewed[i]}" == "$fill100" ]] \
        || fail "viewbig row $i is not a hundred $DOT: ${viewed[i]}"
done
keys viewbig q
ended viewbig
[[ "$ENDED" == 0 ]] || fail "q did not end the 100x30 view"

# 60x12: a row too long to fit whole ends in a dim `>`; a short row
# is not cut at all, a plain cell standing where the marker would, a
# narrower viewer alone marking nothing. `new`'s own buffer holds only
# "fresh", too short ever to be cut at 59 usable cells, so a long line
# is opened below it and undone after, one revision each way. Rows
# lost past the viewer's own still collapse into `+N rows`, N computed
# from the pane's real height and not the plan's own illustration,
# which assumed a status row this session's height may not match.
long="$(printf 'x%.0s' {1..70})"
keys new o "$long" Escape
rows="$("${TMUX[@]}" display -p -t new '#{pane_height}')"
omitted=$((rows - (12 - 1)))
sized viewcut "$DIR" 60 12 "$BIN view $screen"
shown viewcut "+$omitted rows"
readarray -t cut < <("${TMUX[@]}" capture-pane -p -t viewcut)
[[ "${#cut[@]}" == 12 ]] || fail "a 60x12 view has ${#cut[@]} rows, not 12"
[[ "${cut[0]}" == '*note' ]] \
    || fail "viewcut row 0 is not the bufferline: ${cut[0]}"
[[ "${cut[1]}" == fresh ]] \
    || fail "viewcut row 1 (short, uncut) is not just fresh: ${cut[1]}"
[[ "${cut[2]}" == "${long:0:59}>" ]] \
    || fail "viewcut row 2 is not the long row cut at 59, then >: ${cut[2]}"
[[ "${cut[11]}" == "+$omitted rows" ]] \
    || fail "viewcut's last row is not +$omitted rows: ${cut[11]}"
keys viewcut q
ended viewcut
[[ "$ENDED" == 0 ]] || fail "q did not end the 60x12 view"
keys new u

# 80x24 with a selection: `view`'s own screen is `new`'s, colored runs
# and all; the selection is a key typed at `new` alone, so the viewer
# redrawing to show it (with no key of its own) is a Modify, not a
# poll it happened to win.
sized viewsel "$DIR" 80 24 "$BIN view $screen"
shown viewsel fresh
keys new v i w
for ((i = 0; i < 200; i++)); do
    [[ "$("${TMUX[@]}" capture-pane -e -p -t viewsel)" == \
       "$("${TMUX[@]}" capture-pane -e -p -t new)" ]] && break
    sleep 0.01
done
[[ "$("${TMUX[@]}" capture-pane -e -p -t viewsel)" == \
   "$("${TMUX[@]}" capture-pane -e -p -t new)" ]] \
    || fail "viewsel with a selection is not new's own screen"
keys new Escape
keys viewsel q
ended viewsel
[[ "$ENDED" == 0 ]] || fail "q did not end the 80x24 view"

# --- /sys as sysfs: the parameters, the facts, the core -------------
# A file per parameter under /sys/limit, each in decimal and each
# settable; a file per fact under /sys/info, each made at the read and
# written by nobody; /sys/core is everything the Kernel holds, saved in
# one read as a core is.
rights="$("$BIN" cli ls -l /sys)"
grep -qE '^c r-  .*  apis$' <<< "$rights" || fail "/sys/apis is not a c r"
grep -qE '^- r-  .*  core$' <<< "$rights" || fail "/sys/core is not r"
grep -qE '^c r-  .*  info$' <<< "$rights" || fail "/sys/info is not a c r"
facts="$("$BIN" cli ls -l /sys/info)"
[[ "$(grep -c '^- r-  ' <<< "$facts")" == 5 ]] \
    || fail "the five facts are not read-only: $facts"
limits="$("$BIN" cli ls -l /sys/limit)"
[[ "$(grep -c '^- rw  ' <<< "$limits")" == 5 ]] \
    || fail "the five parameters are not rw: $limits"
[[ "$("$BIN" cli cat /sys/limit/log_ring)" == 4096 ]] \
    || fail "log_ring at boot is $("$BIN" cli cat /sys/limit/log_ring)"
# A ring told to keep eight keeps eight from that write on.
poured /sys/limit/log_ring 8 > /dev/null
[[ "$("$BIN" cli dmesg | wc -l)" == 8 ]] \
    || fail "a ring of eight kept $("$BIN" cli dmesg | wc -l) lines"
"$BIN" cli dmesg -t -l notice \
    | grep -q 'limit name=log_ring was=4096 now=8 caller=' \
    || fail "the parameter write is not in the log it sized"
said="$(poured /sys/limit/reentry x 2>&1 >/dev/null)" && code=0 || code=$?
[[ "$said" == "$fault_prefix"*']: host: coreutils.put: Invalid' ]] \
    || fail "a parameter that is no number says: $said"
[[ "$code" == 2 ]] || fail "a refused parameter exits $code"
poured /sys/limit/log_ring 4096 > /dev/null

[[ "$("$BIN" cli cat /sys/info/mem)" == live=* ]] \
    || fail "/sys/info/mem says $("$BIN" cli cat /sys/info/mem)"
# One fact, one path: what stood loose under /sys is not there.
"$BIN" cli cat /sys/mem > /dev/null 2>&1 && code=0 || code=$?
[[ "$code" == 2 ]] || fail "/sys/mem answered a read and exited $code"
# The clock runs while the server does.
up="$("$BIN" cli cat /sys/info/uptime)"
[[ "$("$BIN" cli cat /sys/info/uptime)" -gt "$up" ]] \
    || fail "/sys/info/uptime stood still at $up"
# The two numbers a person cannot read have a reader under /bin, each
# holding nothing and taking nothing.
said="$("$BIN" cli date)"
grep -qE '^[0-9]{4}-[0-9]{2}-[0-9]{2} [0-9]{2}:[0-9]{2}:[0-9]{2}$' \
    <<< "$said" || fail "date says $said"
said="$("$BIN" cli uptime)"
grep -qE '^up ([0-9]+d )?[0-9]+h [0-9]+m [0-9]+s$' <<< "$said" \
    || fail "uptime says $said"
expected_bins="capture
capture_follow
cat
date
dmesg
dmesg_follow
follow
grep
grep_dir
keys
log
ls
stat
tree
uptime
watch"
[[ "$("$BIN" cli ls /bin)" == "$expected_bins" ]] \
    || fail "/bin holds $("$BIN" cli ls /bin)"
"$BIN" cli stat /bin/uptime | grep -q '1 value(' \
    || fail "uptime's value is missing: $("$BIN" cli stat /bin/uptime)"
"$BIN" cli cat /sys/core > "$DIR/core"
[[ "$(head -1 "$DIR/core")" == limit\ * ]] \
    || fail "a core begins $(head -1 "$DIR/core")"
[[ "$(grep -c '^rd ' "$DIR/core")" -gt 20 ]] \
    || fail "a core holds $(grep -c '^rd ' "$DIR/core") rds"
grep -q '^live=' <<< "$(tail -1 "$DIR/core")" \
    || fail "a core does not end at the heap"

# A boot parameter: an editor started at `debug` is already there.
start sysed "$DIR" "$BIN --socket $DIR/sys.sock --sys loglevel=debug sysfile"
editing sysed sysfile
[[ "$("$BIN" cli --socket "$DIR/sys.sock" cat /sys/loglevel)" == debug ]] \
    || fail "--sys did not set the level before the modules loaded"
keys sysed : q ! Enter
ended sysed
[[ "$ENDED" == 0 ]] || fail "the --sys editor did not quit"

[[ ! -e "$DIR/new/note" ]] || fail "a new file exists before its save"
keys new : w q Enter
keys other i "x" Escape : w Enter : q ! Enter
ended new
[[ "$ENDED" == 0 ]] || fail "the first editor did not quit"
ended other
[[ "$ENDED" == 0 ]] || fail "the second editor did not quit"
[[ "$(cat "$DIR/new/note")" == fresh ]] || fail "new file not written"
[[ "$(cat "$DIR/other")" == x ]] || fail "second editor not written"
open="$(sockets)" || fail "$XDG_RUNTIME_DIR is not there"
[[ "$open" == 0 ]] || fail "a socket was left behind"

mkdir "$DIR/leave"
printf 'tee\n' > "$DIR/leave/t.txt"
printf 'you\n' > "$DIR/leave/u.txt"
start leave "$DIR/leave" "$BIN t.txt"
editing leave t.txt
keys leave ix Escape ':e u.txt' Enter
editing leave u.txt
keys leave iy Escape ':q' Enter
shown leave 'E37:' bottom
shown leave 'yyou$'
keys leave ':q!' Enter
shown leave 'E162: .*"t.txt"' bottom
shown leave 'xtee$'
keys leave ':q!' Enter
ended leave
[[ "$ENDED" == 0 ]] || fail "forced quit did not leave the last edit"
printf 'you\n' | cmp - "$DIR/leave/u.txt" || fail "forced quit wrote u.txt"
printf 'tee\n' | cmp - "$DIR/leave/t.txt" || fail "forced quit wrote t.txt"

before_hex=$(stat -c '%i %y' "$DIR/leave/u.txt")
start hexleave "$DIR/leave" "$BIN t.txt"
editing hexleave t.txt
keys hexleave ix Escape ':e u.txt' Enter
editing hexleave u.txt
keys hexleave ':mount hex' Enter
shown hexleave '00000000: 796f'
keys hexleave 10lrA
shown hexleave '00000000: a96f'
keys hexleave ':q!' Enter
shown hexleave 'E162: .*"t.txt"' bottom
shown hexleave 'xtee$'
keys hexleave ':e u.txt' Enter
editing hexleave u.txt
shown hexleave 'you$'
keys hexleave ':q!' Enter
shown hexleave 'xtee$'
keys hexleave ':bd!' Enter
shown hexleave 'you$'
keys hexleave ':wqa' Enter
ended hexleave
[[ "$(stat -c '%i %y' "$DIR/leave/u.txt")" == "$before_hex" ]] ||
    fail "write-all rewrote the discarded hex source"
[[ "$ENDED" == 0 ]] || fail "forced quit did not leave after hex"
printf 'you\n' | cmp - "$DIR/leave/u.txt" || fail "forced quit wrote hex"
printf 'tee\n' | cmp - "$DIR/leave/t.txt" || fail "forced quit wrote t.txt"

# Use a disk-backed source above the eager limit so the peer is still
# streaming when the editor that hosts it quits.
peer_write() {
    local role=$1 host="host-$1" peer="peer-$1" work until
    local socket="$DIR/run/$1.sock" log="$DIR/$1.log"
    mkdir -p "$ROOT/tmp"
    work=$(mktemp -d "$ROOT/tmp/peer-write.XXXXXXXX")
    truncate -s 65M "$work/big"
    printf '\240' > "$work/expected"
    truncate -s 65M "$work/expected"
    start "$host" "$work" "$BIN --socket $socket --log $log big"
    editing "$host" big
    keys "$host" ':mount hex' Enter
    shown "$host" '00000000: 0000'
    if [[ $role == edited ]]; then
        keys "$host" 10lrA
        shown "$host" '00000000: a000'
    fi
    start "$peer" "$work" "$BIN tui --socket $socket $work/big"
    editing "$peer" big
    keys "$peer" ':mount hex' Enter
    if [[ $role == clean ]]; then
        shown "$peer" '00000000: 0000'
        keys "$peer" 10lrA
    fi
    shown "$peer" '00000000: a000'
    keys "$peer" ':w' Enter
    shown "$peer" 'writing' bottom
    keys "$host" ':qa!' Enter
    until=$((SECONDS + 120))
    while [[ ! -s "$DIR/exit-$host" && $SECONDS -lt $until ]]; do
        sleep 0.1
    done
    ended "$host"
    [[ $ENDED == 0 ]] || fail "$host failed to quit"
    cmp "$work/expected" "$work/big" || fail "$host cut the peer's write"
    ! compgen -G "$work/big.*~" || fail "$peer left a temporary file"
    [[ -s $log ]] || fail "missing log for $host"
    ! grep -q 'may remain on the server' "$log" ||
        fail "$host warned about a server that ended"
    ended "$peer"
    rm -r -- "$work"
}
peer_write edited
peer_write clean

mkdir -p "$DIR/drafts/sub"
printf 'one\n' > "$DIR/drafts/u.txt"
printf 'cee\n' > "$DIR/drafts/c.txt"
printf 'bee\n' > "$DIR/drafts/b.txt"
start drafts "$DIR/drafts" "$BIN ."
shown drafts '^sub/'
keys drafts j j j Enter
shown drafts 'cee$'
keys drafts : "pick buffers" Enter
shown drafts '^Buffers>'
shown drafts '^> c.txt$'
keys drafts Enter
editing drafts c.txt
shown drafts 'cee$'
keys drafts : q a Enter
ended drafts
[[ "$ENDED" == 0 ]] || fail "explorer listing prevented quit"

start guarded "$DIR/drafts" "$BIN u.txt"
editing guarded u.txt
keys guarded : new Enter i NONAME Escape C-w j : "explore! sub" Enter
shown guarded '^sub  1:1' bottom
keys guarded : q Enter
editing guarded u.txt
shown guarded '^NONAME'
keys guarded : q a Enter
shown guarded 'E37:' bottom
keys guarded : q a ! Enter
ended guarded
[[ "$ENDED" == 0 ]] || fail "forced explorer quit failed"

mkdir "$DIR/many-plans"
for n in {1..9}; do
    echo "plan $n" > "$DIR/many-plans/p$n.txt"
done
git -C "$DIR/many-plans" init -q
git -C "$DIR/many-plans" add p{1..9}.txt
start manyplans "$DIR/many-plans" "$BIN p1.txt"
editing manyplans p1.txt
keys manyplans i DRAFT Escape
shown manyplans 'DRAFTplan 1'
for n in {2..9}; do
    keys manyplans : "e p$n.txt" Enter
    shown manyplans "^plan $n$"
done
keys manyplans : "e p1.txt" Enter
shown manyplans '^~DRAFTplan 1$'
keys manyplans : qa Enter
shown manyplans 'E37:' bottom
keys manyplans : "qa!" Enter
ended manyplans
[[ "$ENDED" == 0 ]] || fail "could not quit after editing nine plans"

mkdir "$DIR/unlinked"
printf 'one\n' > "$DIR/unlinked/u.txt"
start unlinked "$DIR" "$BIN unlinked/u.txt"
editing unlinked u.txt
keys unlinked i X Escape
shown unlinked '^Xone'
rm "$DIR/unlinked/u.txt"
keys unlinked : w Enter
shown unlinked 'written' bottom
[[ "$(cat "$DIR/unlinked/u.txt")" == Xone ]] || fail "lost recreated text"
keys unlinked i Y Escape
shown unlinked '^YXone'
rm "$DIR/unlinked/u.txt"
keys unlinked : "source unlinked/u.txt" Enter
shown unlinked "E484: Can't open file unlinked/u.txt" bottom
keys unlinked : w Enter
shown unlinked 'written' bottom
[[ "$(cat "$DIR/unlinked/u.txt")" == YXone ]] || fail "lost sourced draft"
keys unlinked i Z Escape
shown unlinked '^ZYXone'
mv "$DIR/unlinked/u.txt" "$DIR/unlinked/saved"
mkfifo "$DIR/unlinked/u.txt"
keys unlinked Z Z
shown unlinked "E212: Can't open file for writing: Busy" bottom
[[ -p "$DIR/unlinked/u.txt" ]] || fail "the write replaced the FIFO"
[[ "$(cat "$DIR/unlinked/saved")" == YXone ]] || fail "lost previous save"
rm -r "$DIR/unlinked"
keys unlinked Z Z
shown unlinked "E212: Can't open file for writing: Gone *$" bottom
shown unlinked '^ZYXone'
shown unlinked '\[+\]' bottom
keys unlinked : q Enter
shown unlinked 'E37:' bottom
keys unlinked : q ! Enter
ended unlinked
[[ "$ENDED" == 0 ]] || fail "the retained editor did not quit"

# --- a new file left unwritten leaves nothing behind -----------------
start gone "$DIR" "$BIN $DIR/new/gone"
shown gone '"new/gone" \[New\]' bottom
editing gone gone
keys gone : q Enter
ended gone
[[ "$ENDED" == 0 ]] || fail ":q on a new file did not quit"
[[ ! -e "$DIR/new/gone" ]] || fail ":q on a new file left one behind"

# --- a new file below a directory that is not there ------------------
start deep "$DIR" "$BIN $DIR/new/a/b/x"
shown deep '"new/a/b/x" \[New DIRECTORY\]' bottom
editing deep x
keys deep i "deep" Escape : w q Enter
ended deep
[[ "$ENDED" == 0 ]] || fail "the deep new file did not quit"
[[ -d "$DIR/new/a/b" ]] || fail "the directories on the way were not made"
[[ "$(cat "$DIR/new/a/b/x")" == deep ]] || fail "the deep file not written"

# --- a directory: the listing, Enter into a file, :q -----------------
# `reovim .` is a region over a Container, which is the explorer's
# shape and not Vim's: one entry a line, `../` first, then the
# directories with a `/`, then the files. Enter hands the file under
# the cursor to Vim, and the status row is named after it.
mkdir -p "$DIR/tree/sub"
echo one > "$DIR/tree/note"
start explore "$DIR/tree" "$BIN ."
shown explore '^tree  1:1  \[readonly\]' bottom
shown explore '^\.\./'
keys explore j j
shown explore '^tree  3:1  \[readonly\]' bottom
touch "$DIR/tree/new.txt"
keys explore 0
shown explore '^new\.txt'
shown explore '^tree  4:1  \[readonly\]' bottom
rm "$DIR/tree/new.txt"
keys explore ':checktime' Enter
shown explore '^tree  3:1  \[readonly\]' bottom
if "${TMUX[@]}" capture-pane -p -t explore | grep -q '^new\.txt'; then
    fail "removed name stayed in the directory"
fi
keys explore Enter
editing explore note
shown explore 'one$'
keys explore : q Enter
ended explore
[[ "$ENDED" == 0 ]] || fail ":q left the file the listing opened"

# A side listing updates on checktime and on the key that enters it.
mkdir -p "$DIR/side-plans/notes"
echo draft > "$DIR/side-plans/plan.md"
start sidecheck "$DIR/side-plans" "$BIN plan.md"
editing sidecheck 'plan.md'
keys sidecheck ':e notes' Enter
shown sidecheck '^notes  1:1  \[readonly\]' bottom
keys sidecheck C-w l
editing sidecheck 'plan.md'
touch "$DIR/side-plans/notes/added"
keys sidecheck ':checktime' Enter
shown sidecheck '^added'
touch "$DIR/side-plans/notes/another"
keys sidecheck C-w h
shown sidecheck '^another'
shown sidecheck '^notes  1:1  \[readonly\]' bottom
rm -r "$DIR/side-plans/notes"
echo revision > "$DIR/side-plans/plan.md"
keys sidecheck ':checktime' Enter
shown sidecheck 'notes: directory gone' bottom
shown sidecheck 'revision$'
keys sidecheck ':qa!' Enter
ended sidecheck
[[ "$ENDED" == 0 ]] || fail "lost listing blocked quit"

# A large directory must not overflow the event ring on first read.
mkdir "$DIR/many"
touch "$DIR/many"/file{0000..1999}
start many "$DIR/many" "$BIN ."
shown many '^file0000'
keys many G
shown many '^file1999'
said="$("$BIN" cli dmesg)"
[[ "$said" != *"overflow caller="* ]] || fail "listing overflowed the ring"
keys many ':qa!' Enter
ended many
[[ "$ENDED" == 0 ]] || fail "the large listing did not quit"

# Window options set at startup follow a file opened from the listing.
mkdir -p "$DIR/tree-config/reovim"
printf 'set number\nset explorer=float\n' > "$DIR/tree-config/reovim/init"
start tree-init "$DIR/tree" "XDG_CONFIG_HOME='$DIR/tree-config' $BIN ."
shown tree-init 'note'
keys tree-init G Enter
editing tree-init note
shown tree-init '^ *1 one$'
keys tree-init ':set number?' Enter
shown tree-init '^number: on' bottom
keys tree-init ':qa!' Enter
ended tree-init
[[ "$ENDED" == 0 ]] || fail "the directory init editor did not quit"

# Dismiss the startup listing to the shell in the init's working directory.
printf '%s\n' 'cd sub' 'set number' 'set explorer=window' cli \
    > "$DIR/tree-config/reovim/init"
start tree-cli "$DIR/tree" "XDG_CONFIG_HOME='$DIR/tree-config' $BIN ."
shown tree-cli '^ *1 \.\./$'
keys tree-cli ':q' Enter
shown tree-cli '/tree/sub > *$'
keys tree-cli 'pwd' Enter
shown tree-cli '/tree/sub$'
keys tree-cli C-d
shown tree-cli '^\[No Name\]  1:1  r[0-9]' bottom
keys tree-cli ':qa!' Enter
ended tree-cli
[[ "$ENDED" == 0 ]] || fail "the shell did not return to the file window"

# Check the actual preset and the editor's own message stream.
check_kind_preset() {
    local root=/session/1/client/1/self/vim
    local -a cli=("$BIN" cli)
    if [[ -n "${1:-}" ]]; then cli+=(--socket "$1"); fi
    "${cli[@]}" cat "$root/keymap" > "$DIR/kind-map"
    grep -Fx 'bind -in window.kind=directory q "quit" "Close the listing"' \
        "$DIR/kind-map" || fail 'missing directory binding'
    "${cli[@]}" cat "$root/messages" > "$DIR/kind-messages"
    if grep -aFq 'unserved fact window.kind' "$DIR/kind-messages"; then
        fail 'window.kind unavailable at startup'
    fi
}

# Both splits return to the shared unnamed draft after the listing closes.
start tree-split "$DIR/tree" "$BIN"
editing tree-split '\[No Name\]'
keys tree-split ':set explorer=window' Enter ':split' Enter ':e .' Enter
shown tree-split '^note$'
keys tree-split ':set list' Enter
shown tree-split '^note\$$'
colored=$("$BIN" cli --color capture \
    /session/1/client/1/self/dev/display/0/text)
dim_eol=$'\e[2;38;2;79;82;88m$\e[0m'
[[ "$colored" == *$'../\e[0m'"$dim_eol"* ]] || fail "listing end: $colored"
keys tree-split ':q' Enter
shown tree-split '^\[No Name\]  1:1  r[0-9]' bottom
keys tree-split 'ishared draft' Escape
shown tree-split '^\[No Name\].*r[0-9]*\[+\]' bottom
shown tree-split '^shared draft$'
shared=$("${TMUX[@]}" capture-pane -p -t tree-split | grep -cx 'shared draft')
[[ "$shared" == 2 ]] || fail "the two splits no longer share their draft"
keys tree-split ':qa!' Enter
ended tree-split
[[ "$ENDED" == 0 ]] || fail "the shared unnamed draft did not survive"

# The explorer colors a Container bold blue, the same rule a listing
# colors names by; a socket of its own so a plain `cli` reaches it.
start colors "$DIR/tree" "$BIN --socket $DIR/colors.sock ."
shown colors '^tree  1:1  \[readonly\]' bottom
shown colors '^\.\./'
colored="$("$BIN" cli --socket "$DIR/colors.sock" --color capture \
    /session/1/client/1/self/dev/display/0/text | head -n -1)"
# The panel supplies the background while the directory supplies bold blue.
[[ "$colored" == *$'\x1b[1;34;48;2;'*'m../'$'\x1b[0m'* ]] \
    || fail "../ is not bold blue: $colored"
plain="$("$BIN" cli --socket "$DIR/colors.sock" capture \
    /session/1/client/1/self/dev/display/0/text | head -n -1 | sed 's/ *$//')"
[[ "$plain" == "$("${TMUX[@]}" capture-pane -p -t colors)" ]] \
    || fail "the plain capture of a coloured name is not the pane: $plain"
keys colors : q Enter
shown colors '\[No Name\].* r[0-9]' bottom
keys colors : q Enter
ended colors
[[ "$ENDED" == 0 ]] || fail ":q left the coloured listing"

# Keep the 20,000-entry fixture on the build disk.
mkdir -p "$ROOT/tmp"
large=$(mktemp -d "$ROOT/tmp/explorer-smoke.XXXXXXXX")
mkdir "$large/many"
touch "$large"/many/f{00001..20000}
echo original > "$large/one"
green_entry() {
    local capture pattern
    capture=$("$BIN" cli --socket "$DIR/large.sock" --color capture \
        /session/1/client/1/self/dev/display/0/text)
    pattern=$'\033\[32(;[0-9;]+)?m'"$1"
    [[ $capture =~ $pattern ]] || fail "$1 missing its green foreground"
}
for name in large-start large-edit; do
    arg=many
    [[ $name == large-start ]] || arg=one
    start "$name" "$large" "$BIN --socket $DIR/large.sock $arg"
    if [[ $name == large-edit ]]; then
        editing "$name" one
        keys "$name" ':e many' Enter
    fi
    shown "$name" '^many  1:1  \[readonly\]' bottom
    green_entry f00001
    keys "$name" j
    shown "$name" '^many  2:1  \[readonly\]' bottom
    keys "$name" G
    shown "$name" '^many  20001:1  \[readonly\]' bottom
    green_entry f20000
    keys "$name" ':qa!' Enter
    ended "$name"
    [[ $ENDED == 0 ]] || fail "$name did not quit"
done
rm -r -- "$large"

# A directory named on the command line is listed the same way, and
# quitting that listing returns to the empty file window.
start subdir "$DIR" "$BIN tree/sub"
shown subdir '^sub  1:1  \[readonly\]' bottom
shown subdir '^\.\./'
keys subdir : q Enter
shown subdir '\[No Name\].* r[0-9]' bottom
keys subdir : q Enter
ended subdir
[[ "$ENDED" == 0 ]] || fail ":q in the listing did not quit"

# --- :explore from a file: its directory, and back into the file -----
# `:exp[lore]` is Vim asking its Client for another rd in this region.
# With no name it is the directory the file is in, which the table
# gives the listing. Enter focuses that file, and the listing stays open.
start explored "$DIR/tree" "$BIN note"
editing explored note
keys explored : e x p Enter
shown explored '^tree  1:1  \[readonly\]' bottom
shown explored '^\.\./'
keys explored j j Enter
editing explored note
shown explored 'one$'
keys explored i x Escape : e x p l o r e Enter
shown explored '^tree  1:1  \[readonly\]' bottom
shown explored '^\.\./'
keys explored : q Enter
shown explored '^xone$'
shown explored 'note .*\[+\]' bottom
keys explored : q ! Enter
ended explored
[[ "$ENDED" == 0 ]] || fail ":q! left the listing :explore made"
[[ "$(cat "$DIR/tree/note")" == one ]] || fail ":explore! wrote the draft"

# --- one Vim across a swap: a register crosses a listing and a pick -
# The editor is one `Editor` started again at each swap (01.0), so a
# register survives `:explore` and the pick that follows it, as it
# survives any other swap.
mkdir "$DIR/kept"
echo alpha > "$DIR/kept/a"
echo beta > "$DIR/kept/b"
start kept "$DIR/kept" "$BIN a"
editing kept a
keys kept y y : e x p Enter
shown kept '^kept  1:1  \[readonly\]' bottom
shown kept '^\.\./'
keys kept j j Enter
editing kept b
keys kept p : w q Enter
ended kept
[[ "$ENDED" == 0 ]] || fail "the kept tree did not quit"
[[ "$(cat "$DIR/kept/b")" == $'beta\nalpha' ]] \
    || fail "the register did not cross :explore: $(cat "$DIR/kept/b")"

# --- m a, G, ' a: a mark that survives the jump; /self/vim/marks -----
mkdir "$DIR/marks"
printf 'one\ntwo\nthree\n' > "$DIR/marks/a"
start marks "$DIR/marks" "$BIN a"
editing marks a
keys marks m a G "'" a
keys marks : c a t Space / s e l f / v i m / m a r k s Enter
shown marks 'a 1 0$'
keys marks q
keys marks : q Enter
ended marks
[[ "$ENDED" == 0 ]] || fail "the marks pane did not quit"

# --- G, gg, C-o, C-o, Tab: the jump list; /self/vim/jumps ------------
mkdir "$DIR/jumps"
printf 'one\ntwo\nthree\nfour\nfive\n' > "$DIR/jumps/a"
start jumps "$DIR/jumps" "$BIN a"
editing jumps a
keys jumps G
shown jumps 'a  5:1'
keys jumps g g
shown jumps 'a  1:1'
keys jumps C-o
shown jumps 'a  5:1'
# Past the oldest end, no count typed: moves nothing, still line 5.
keys jumps C-o
shown jumps 'a  5:1'
# Ctrl-I: no terminal tells it from Tab, which is what a real one
# gives crossterm and `decode` answers `Key::Tab` from.
keys jumps C-i
shown jumps 'a  1:1'
keys jumps : c a t Space / s e l f / v i m / j u m p s Enter
shown jumps ' 5 0'
keys jumps q
keys jumps : q Enter
ended jumps
[[ "$ENDED" == 0 ]] || fail "the jumps pane did not quit"

# --- :g deletes marked lines; one undo restores the whole run -------
mkdir "$DIR/marked"
printf 'one\nTODO two\nthree\nTODO four\nfive\n' > "$DIR/marked/a"
start marked "$DIR/marked" "$BIN a"
editing marked a
keys marked : g / T O D O / d Enter
# The retained lines are visible before execution too; wait for deletion.
for ((i = 0; i < 2000; i++)); do
    if ! "${TMUX[@]}" capture-pane -p -t marked | grep -q '^TODO '
    then
        break
    fi
    sleep 0.001
done
shown marked '^one$'
shown marked '^three$'
shown marked '^five$'
if "${TMUX[@]}" capture-pane -p -t marked | grep -q '^TODO '
then
    fail "global left a marked line"
fi
keys marked u
shown marked '^TODO two$'
shown marked '^TODO four$'
keys marked : h e l p Space '"' g l o b a l '"' Enter
shown marked 'global \[spec\]'
keys marked : q ! Enter
ended marked
[[ "$ENDED" == 0 ]] || fail "the marked pane did not quit"

# --- :cli: a shell in a region of its own ----------------------------
# `:cli` is Vim asking its Client for this region in the Plugin the
# name `cli` stands for, over where the `:` line's own lines stand:
# the directory the file is in. A line is typed at the prompt, run and
# answered above the next one; Ctrl-D gives the region back to the
# file it came from, which is a fresh Vim over it.
mkdir -p "$DIR/shell"
echo one > "$DIR/shell/note"
echo a > "$DIR/shell/alpha"
start clibuf "$DIR/shell" "$BIN note"
editing clibuf note
keys clibuf : c l i Enter
# The pane keeps no trailing space, so the prompt ends at the `>`.
shown clibuf "^/module/fs/root$DIR/shell >$"
# Tab on the empty prompt: several candidates, declared names among
# them, are a row above the prompt that comes back empty.
keys clibuf Tab
shown clibuf 'cat'
shown clibuf 'ls'
keys clibuf l s Enter
shown clibuf '^alpha  note$'
echo spaced > "$DIR/shell/my file"
keys clibuf c a t Space '"' m y Space f i l e '"' Enter
shown clibuf '^spaced$'
# The one host that runs with color: what it paints on the way to its
# own region it does not put in a file, whose Show is plain data.
: > "$DIR/shell/f"
keys clibuf l s " " / m o d u l e " " "|" " " p u t " " f Enter
keys clibuf C-d
editing clibuf note
shown clibuf '^one$'
keys clibuf : q Enter
ended clibuf
[[ "$ENDED" == 0 ]] || fail ":q after the cli buffer did not quit"

# --- reovim a b c: the ask, and the rest opened as drafts ------------
# `missing` is not on disk, said in the log and skipped, the run going
# on to `c`; `a`, `b` and `c` are drafts, `a`'s being the ask's own.
mkdir -p "$DIR/several"
echo alpha > "$DIR/several/a"
echo beta > "$DIR/several/b"
echo gamma > "$DIR/several/c"
start several "$DIR/several" "$BIN a b missing c"
editing several a
listed="$("$BIN" cli ls /session/1/client/1/self/dev/buffers)"
# The three user drafts precede the two owned bar drafts.
[[ "$listed" == $'0\n1\n2\n3\n4' ]] \
    || fail "several's drafts are $(tr '\n' ' ' <<< "$listed")"
for draft in 3 4; do
    owner="$("$BIN" cli cat \
        "/session/1/client/1/self/dev/buffers/$draft/owner" \
        | od -An -tu8 | tr -d ' \n')"
    [[ -n "$owner" && "$owner" != 18446744073709551615 ]] \
        || fail "bar draft $draft is not owned"
done
"$BIN" cli dmesg -t | grep -q "^open .*/several/missing: gone\$" \
    || fail "missing is not said in the log"
keys several x : b n Enter
editing several b
keys several : b u f f e r s Enter
shown several '0 #+'
keys several q
keys several : q Enter
shown several 'E162:' bottom
editing several a
keys several u : b d Enter
editing several b
# The draft `:bd` closed is gone from the Kernel's mirror too: the
# listing from here, taken once above, is one shorter, and an op on the
# old row is refused.
buffers=/session/1/client/1/self/dev/buffers
listed="$("$BIN" cli ls "$buffers")"
[[ "$listed" == $'1\n2\n3\n4' ]] \
    || fail "after :bd the listing is $(tr '\n' ' ' <<< "$listed")"
refused="$("$BIN" cli cat "$buffers/0/source" 2>&1 >/dev/null)" \
    && fail "the closed draft still answers"
# A name the Client does not hold is not there, as the Kernel's own
# lookup of one says, and not an op the Client cannot do.
[[ "$refused" == *': host: coreutils.cat: Invalid' ]] \
    || fail "the closed draft says ${refused##*: }, not Invalid"
"$BIN" cli cat "$buffers/1/source" >/dev/null \
    || fail "the kept draft does not answer"
keys several : c l i Enter
keys several l s " " / s e l f / d e v / b u f f e r s Enter
shown several '^1  2  3  4  6$'
# The cli buffer came after the listing this shell took: the Client
# says a name came under `buffers`, so the mirror lists it too.
listed="$("$BIN" cli ls "$buffers")"
[[ "$listed" == $'1\n2\n3\n4\n6' ]] \
    || fail "after :cli the listing is $(tr '\n' ' ' <<< "$listed")"
keys several C-d
editing several b
listed="$("$BIN" cli ls "$buffers")"
[[ "$listed" == $'1\n2\n3\n4' ]] \
    || fail "the cli transcript outlived its owner: $listed"
keys several : q Enter
ended several
[[ "$ENDED" == 0 ]] || fail "the several tree did not quit"

# --- startup lines, and the config directory's fallback/isolation -----
mkdir -p "$DIR/rc" "$DIR/rc-home/reovim"
printf 'foo\n' > "$DIR/rc/f"
printf '# mine\nset ic\nnosuch\n' > "$DIR/rc-home/reovim/init"
start rc "$DIR/rc" "XDG_CONFIG_HOME='$DIR/rc-home' $BIN f"
editing rc f
if "${TMUX[@]}" capture-pane -p -t rc | grep -q 'E492'
then
    fail "the init failure leaked into the first frame"
fi
# The master's whole-file rule: line 3 refuses line 2's option too.
rc_options=/session/1/client/1/self/vim/options
[[ "$("$BIN" cli cat "$rc_options/ignorecase")" == 0 ]] \
    || fail "a refused init changed ignorecase"
keys rc / F o o Enter
shown rc 'E486: Pattern not found: Foo'
init_lines="$("$BIN" cli dmesg -t | grep '^init:')"
[[ "$init_lines" == 'init:3: E492: Not an editor command: nosuch' ]] \
    || fail "init diagnostics: $init_lines"
keys rc : q Enter
ended rc
[[ "$ENDED" == 0 ]] || fail "the init pane did not quit"

# Only a child gets this owned HOME; the user's config is never written.
mkdir -p "$DIR/rc-default-home/.config/reovim"
printf 'set ic\n' > "$DIR/rc-default-home/.config/reovim/init"
start rc-default "$DIR/rc" \
    "HOME='$DIR/rc-default-home' XDG_CONFIG_HOME=relative $BIN f"
editing rc-default f
keys rc-default / F o o Enter x
shown rc-default '^oo$'
keys rc-default u : q Enter
ended rc-default
[[ "$ENDED" == 0 ]] || fail "the default config pane did not quit"

start rc-empty "$DIR/rc" \
    "HOME='$DIR/rc-default-home' XDG_CONFIG_HOME='$DIR/config' $BIN f"
editing rc-empty f
keys rc-empty / F o o Enter
shown rc-empty 'E486: Pattern not found: Foo'
keys rc-empty : q Enter
ended rc-empty
[[ "$ENDED" == 0 ]] || fail "the isolated config pane did not quit"

# Window mode keeps the keyboard across splits, swaps and close.
mkdir "$DIR/tiles"
printf 'tile-start\nsecond\n' > "$DIR/tiles/plan.md"
start tiles "$DIR/tiles" "$BIN plan.md"
editing tiles plan.md
tile_cursor() {
    "${TMUX[@]}" display -p -t tiles '#{cursor_x} #{cursor_y}'
}
keys tiles Space w
shown tiles 'WINDOW'
# A terminal can send Escape and j together as Alt-j.
keys tiles M-j
shown tiles 'plan.md  2:1  r'
keys tiles g g Space w
shown tiles 'WINDOW'
keys tiles '|'
shown tiles 'tile-start.*tile-start'
read -r right top < <(tile_cursor)
(( right >= 40 )) || fail "split did not focus the right tile"
keys tiles l
[[ "$(tile_cursor)" == "$right $top" ]] || fail "l moved past the right edge"
keys tiles '-'
shown tiles '^ *│tile-start'
read -r col bottom < <(tile_cursor)
(( col == right && bottom > top )) || fail "split did not focus below"
keys tiles j
[[ "$(tile_cursor)" == "$right $bottom" ]] || fail "j moved past the bottom"
keys tiles H '='
read -r left row < <(tile_cursor)
(( left < right && row == top )) || fail "swap did not carry focus left"
pane="$("${TMUX[@]}" capture-pane -p -t tiles)"
grep -q 'tile-start.*tile-start' <<< "$pane" || fail "top tiles missing"
grep -q '^ *│tile-start' <<< "$pane" || fail "lower right tile missing"
keys tiles c Escape
pane="$("${TMUX[@]}" capture-pane -p -t tiles)"
[[ "$pane" != *WINDOW* ]] || fail "Escape left window mode active"
mapfile -t starts < <(grep 'tile-start' <<< "$pane")
[[ "${#starts[@]}" == 2 && "${starts[0]}" == "${starts[1]}" &&
    "${starts[0]}" != *tile-start*tile-start* ]] \
    || fail "closing the left tile did not leave two full-width rows"
keys tiles Space w '|' Escape
keys tiles j i X BSpace C-h L
shown tiles 'Ltile-start'
read -r col row < <(tile_cursor)
(( col < right && row == top )) || fail "insert did not continue on the left"
shown tiles 'INSERT'
keys tiles Escape : w Enter
holds "$DIR/tiles/plan.md" $'Ltile-start\nsecond'
keys tiles : q a Enter
ended tiles
[[ "$ENDED" == 0 ]] || fail "window mode pane did not quit"

# --- a leader bound by init, one bound live, and M-x ------------------
# The init replaces the default Space leader with backslash and binds write.
# A live binding adds quit. The keymap cell lists both. The terminal sends
# ALT and the char in one read for `M-x`, which `cli keys` cannot.
mkdir -p "$DIR/bound" "$DIR/bound-home/reovim"
printf 'one\n' > "$DIR/bound/f"
printf '%s\n' 'set leader=\' 'bind <Leader>w write' \
    > "$DIR/bound-home/reovim/init"
start bound "$DIR/bound" "XDG_CONFIG_HOME='$DIR/bound-home' $BIN f"
editing bound f
check_kind_preset
keys bound x '\' w
holds "$DIR/bound/f" 'ne'

# The same `bind`, typed live. `<` and `>` are the notation's own and
# no key name of tmux's.
keys bound : b i n d Space '<' L e a d e r '>' q Space q u i t Enter
vim=/session/1/client/1/self/vim
keymap="$("$BIN" cli cat "$vim/keymap")"
wanted=$'bind <C-CR> "FipeRun" "Run code block"'
wanted+=$'\nbind <Leader>/ "sg" "Search cwd"'
wanted+=$'\nbind <Leader>Y "point -yank -text" "Copy reference and text"'
wanted+=$'\nbind <Leader>bd "bd" "Close buffer"'
wanted+=$'\nbind <Leader>bl "pick buffers" "List buffers"'
wanted+=$'\nbind <Leader>e "ExplorerToggle" "Directory explorer"'
wanted+=$'\nbind <Leader>fb "pick buffers" "Switch buffer"'
wanted+=$'\nbind <Leader>ff "pick files" "Find file"'
wanted+=$'\nbind <Leader>gb "GitBranches" "Git branches"'
wanted+=$'\nbind <Leader>ghb "GitBlameLine" "Blame line"'
wanted+=$'\nbind <Leader>ghp "GitPreviewHunk" "Preview hunk"'
wanted+=$'\nbind <Leader>ghr "GitResetHunk" "Reset hunk"'
wanted+=$'\nbind <Leader>ghs "GitStageHunk" "Stage hunk"'
wanted+=$'\nbind <Leader>gl "GitLog" "Git log"'
wanted+=$'\nbind <Leader>q quit'
wanted+=$'\nbind <Leader>qa "qa" "Quit all"'
wanted+=$'\nbind <Leader>sC "pick commands" "Find command"'
wanted+=$'\nbind <Leader>sg "sg" "Search file contents"'
wanted+=$'\nbind <Leader>tL "set relativenumber!" "Toggle relative numbers"'
wanted+=$'\nbind <Leader>tT "set syntax!" "Toggle syntax highlighting"'
wanted+=$'\nbind <Leader>tb "set colorscheme!" "Cycle color scheme"'
wanted+=$'\nbind <Leader>tc "set conceal!" "Toggle Markdown markers"'
wanted+=$'\nbind <Leader>tg "set indentguides!" "Toggle indent guides"'
wanted+=$'\nbind <Leader>th "set hlsearch!" "Toggle search highlights"'
wanted+=$'\nbind <Leader>tl "set number!" "Toggle line numbers"'
wanted+=$'\nbind <Leader>tw "set wrap!" "Toggle wrap"'
wanted+=$'\nbind <Leader>uo "options" "Options list"'
wanted+=$'\nbind <Leader>w write'
wanted+=$'\nbind <Leader>y "point -yank" "Copy point to clipboard"'
wanted+=$'\nbind <M-x> "pick commands" "Run command"'
wanted+=$'\nbind <S-CR> "FipeRunNext" "Run next code block"'
wanted+=$'\nbind [b "bprevious" "Previous buffer"'
wanted+=$'\nbind [d "DiagnosticPrevious" "Previous diagnostic"'
wanted+=$'\nbind [h "GitPreviousHunk" "Previous Git hunk"'
wanted+=$'\nbind ]b "bnext" "Next buffer"'
wanted+=$'\nbind ]d "DiagnosticNext" "Next diagnostic"'
wanted+=$'\nbind ]h "GitNextHunk" "Next Git hunk"'
wanted+=$'\nbind -in window.kind=directory q "quit" "Close the listing"'
[[ "$keymap" == "$wanted" ]] \
    || fail "the keymap holds $(tr '\n' ' ' <<< "$keymap")"
[[ "$("$BIN" cli cat "$vim/options/leader")" == '\' ]] \
    || fail "the leader is $("$BIN" cli cat "$vim/options/leader")"

# Default pickers follow the configured leader. M-x chooses a declared
# command; the explicit cli command retains command-buffer completion.
keys bound '\'
shown bound 'Find file'
keys bound Escape
[[ "$("${TMUX[@]}" capture-pane -p -t bound)" != *'Find file'* ]] \
    || fail "which-key outlived its prefix"
keys bound '\' f f
shown bound '^Files>'
keys bound Escape
keys bound '\' f b
shown bound '^Buffers>'
keys bound Escape
keys bound '\' / n e
shown bound '^Grep> ne'
shown bound '^> f:1:1'
shown bound '^  f:1:1'
keys bound Enter
editing bound f
keys bound M-x
shown bound '^Commands>'
keys bound n o h l s e a r c h Enter
editing bound f
keys bound : c l i Enter
shown bound "^/module/fs/root$DIR/bound >$"
keys bound Tab
shown bound 'cat'
shown bound 'ls'
keys bound C-d
editing bound f
keys bound : 'set tm=1' Enter '\' q
ended bound
[[ "$ENDED" == 0 ]] || fail "the bound pane did not quit"

# --- finding two plans, switching buffers and discovering how to quit ---
mkdir -p "$DIR/plans" "$DIR/plans-home/reovim"
printf 'Plan the launch\n' > "$DIR/plans/launch.md"
printf 'Finish the checklist\nReview changes\n' > "$DIR/plans/review.md"
cp -R "$DIR/plans" "$DIR/plan-copy"

# A hosted warning yields the row and remains in message history.
start refused "$DIR/plan-copy" "$BIN --log missing/log review.md"
shown refused '^log missing/log:' bottom
keys refused i
shown refused 'INSERT' bottom
keys refused Escape : nosuchcommand Enter
shown refused '^E492:' bottom
keys refused : messages Enter
shown refused '^tui \[warn\] log missing/log:'
keys refused q : q Enter
ended refused
[[ "$ENDED" == 0 ]] || fail "the editor did not quit after a warning"

printf '%s\n' 'bind <Leader>q "2"' > "$DIR/plans-home/reovim/init"
start plans "$DIR/plans" "XDG_CONFIG_HOME='$DIR/plans-home' $BIN review.md"
editing plans review.md
keys plans Space f f
shown plans '^Files>'
keys plans l a u n c h
shown plans '^> launch.md'
keys plans Enter
editing plans launch.md
keys plans Space / c h e c k l i s t
shown plans '^> review.md:1:12'
keys plans Enter
editing plans review.md
keys plans Space b l
shown plans '^Buffers>'
shown plans '^..launch.md$'
shown plans '^..review.md$'
keys plans l a u n c h Enter
editing plans launch.md
keys plans ']' b
editing plans review.md
keys plans '[' b
editing plans launch.md
keys plans Space b d
editing plans review.md
keys plans Space b l l a u n c h
shown plans 'No matches'
keys plans Escape Space s C q u i t
shown plans '^Commands> quit'
shown plans ':qa  <Leader>qa  Quit all'
keys plans Escape : 'set tm=1' Enter g g 0 Space q
shown plans 'review.md  2:1  r'
keys plans : 'set tm=4294967295' Enter g g 0 Space q x
shown plans '^[+ ]*eview changes'
keys plans : w Enter
holds "$DIR/plans/review.md" $'Finish the checklist\neview changes'
# The binding belongs to the left split, where it was typed.
keys plans : 'vsplit launch.md' Enter : 'bind <Leader>q set nu' Enter
editing plans launch.md
keys plans Space q
"${TMUX[@]}" send-keys -t plans -l $'\e[<0;60;3M\e[<0;60;3m'
keys plans : 'set nu?' Enter
shown plans 'number: off' bottom
keys plans C-w w : 'set nu?' Enter
shown plans 'number: on' bottom
"$BIN" cli -c "keys \"$board\" \"<Space>qa\""
ended plans
[[ "$ENDED" == 0 ]] || fail "quit all did not close the plan editor"

# Two file tiles retain their viewport behind both output placements.
mkdir -p "$DIR/places"
for name in plan review; do
    seq -f "$name line %02g" 70 > "$DIR/places/$name.md"
done
places_sock="$DIR/places.sock"
sized places "$DIR/places" 120 30 "$BIN --socket $places_sock plan.md"
editing places plan.md
keys places : 'vsplit review.md' Enter 4 0 G 0
shown places 'review.md  40:1' bottom
places_view() {
    "${TMUX[@]}" capture-pane -p -t places | head -n -1
}
places_point() {
    "${TMUX[@]}" display-message -p -t places '#{cursor_x} #{cursor_y}'
}
before="$(places_view)"
point="$(places_point)"
keys places : ls Enter
shown places '^:ls *$'
panel="$(places_view)"
grep -q 'review line.*plan line\|plan line.*review line' <<< "$panel" \
    || fail 'the file tiles vanished above the listing'
grep -q '^plan[.]md *$' <<< "$panel" \
    || fail 'the listing does not span both file windows'
keys places C-w c
shown places 'review.md  40:1' bottom
[[ "$(places_view)" == "$before" && "$(places_point)" == "$point" ]] \
    || fail 'dismissing the listing changed the file viewport or cursor'
keys places : 'set output=float' Enter
shown places 'output: float' bottom
keys places : ls Enter
shown places '^.\{12\}:ls'
float="$(places_view)"
[[ "$(sed -n '4p' <<< "$float")" =~ ^.{12}:ls ]] \
    || fail 'the output float is off centre'
ink="$("$BIN" cli --socket "$places_sock" --color capture \
    /session/1/client/1/self/dev/display/0/text)"
[[ "$ink" == *$'\e[2mplan line'* || "$ink" == *$'\e[2mreview line'* ]] \
    || fail 'the captured file behind the float lacks the dim attribute'
[[ "${ink%%$'\n'*}" == *$'\e[2;'*'plan.md'* ]] \
    || fail 'the tabline behind the float lost its dim attribute'
keys places Escape
shown places 'review.md  40:1' bottom
keys places i UNSAVED Escape : ls Enter
shown places '^.\{12\}:ls'
keys places : bd Enter
shown places 'UNSAVEDreview line 40'
keys places : bd Enter
shown places 'E89: No write' bottom
keys places : ls Enter
shown places '^.\{12\}:ls'
keys places : 'e plan.md' Enter
shown places 'plan.md  1:1' bottom
keys places : new Enter i KEEP-UNNAMED Escape : ls Enter
shown places '^.\{12\}:ls'
keys places : 'e review.md' Enter
shown places 'E37: No write' bottom
grep -q '^.\{12\}:ls' <<< "$(places_view)" \
    || fail 'a refused buffer change dismissed the listing'
keys places Z Z
shown places '\[No Name\]' bottom
grep -q 'KEEP-UNNAMED' <<< "$(places_view)" \
    || fail 'write-quit in the listing lost the unnamed draft'
keys places : 'qa!' Enter
ended places
[[ "$ENDED" == 0 ]] || fail 'the placed-window editor did not quit'

mkdir -p "$DIR/save-home/reovim"
printf '%s\n' 'bind <Leader>s write' 'bind <Leader>sa wall' \
    > "$DIR/save-home/reovim/init"
printf 'original\n' > "$DIR/plans/save.txt"
start saveclick "$DIR/plans" "XDG_CONFIG_HOME='$DIR/save-home' $BIN save.txt"
editing saveclick save.txt
keys saveclick : 'set tm=4294967295' Enter : vsplit Enter i x Escape Space s
"${TMUX[@]}" send-keys -t saveclick -l $'\e[<0;60;3M\e[<0;60;3m'
holds "$DIR/plans/save.txt" xoriginal
shown saveclick 'Window switch refused during write' bottom
keys saveclick : qa Enter
ended saveclick
[[ "$ENDED" == 0 ]] || fail 'the saved splits did not close'

# Prose fits at 60 columns on open; a long code line stays on one row.
paragraph='Read the release plan and review every pending change'
item='- Check the release notes and record each verified result'
printf '%s %s\n%s %s\n' "$paragraph" 'before final approval.' \
    "$item" 'within the report.' > "$DIR/plans/wrapping.md"
sized prose "$DIR/plans" 60 12 "$BIN wrapping.md"
editing prose wrapping.md
shown prose "^$paragraph"
shown prose '^↪before final approval[.]'
shown prose "^$item"
shown prose '^↪ within the report[.]'
printf '%s %s\n%s\n' "$paragraph" 'CODE-END' 'next source line' \
    > "$DIR/plans/wrapping.rs"
keys prose : 'e wrapping.rs' Enter
editing prose wrapping.rs
shown prose '^next source line'
text="$("${TMUX[@]}" capture-pane -p -t prose)"
[[ "$text" != *CODE-END* ]] || fail 'code wrapped on open'
keys prose : q Enter
ended prose
[[ "$ENDED" == 0 ]] || fail 'the prose window did not quit'

# The last word of the plan's long first line can only appear with wrap.
# The number beside the second heading belongs to the file behind the list.
printf '%s%080d%s\n%s\n' '# Roadmap ' 0 ' NEXT-MILESTONE' '## Tasks' \
    > "$DIR/plans/preview.md"
start preview "$DIR/plans" "$BIN preview.md"
editing preview preview.md
keys preview : "set nowrap" Enter
# The message and option cell must agree after each press on the plan.
toggle_pair() {
    local key="$1" name="$2" opening="$3" changed="$4" value label actual
    for value in "$changed" "$opening"; do
        case "$value" in
            0) label=off ;;
            1) label=on ;;
            *) label="$value" ;;
        esac
        keys preview Space t "$key"
        shown preview "$name: $label" bottom
        actual="$("$BIN" cli cat "$vim/options/$name")"
        [[ "$actual" == "$value" ]] || fail "$name held $actual after t$key"
    done
}
toggle_pair w wrap 0 1
toggle_pair l number 0 1
toggle_pair L relativenumber 0 1
toggle_pair g indentguides 1 0
toggle_pair h hlsearch 0 1
toggle_pair b colorscheme default alternate
toggle_pair c conceal 1 0
toggle_pair T syntax 1 0
for finish in Escape Enter; do
    keys preview Space u o
    shown preview 'colorscheme: default'
    keys preview / '^wrap' Enter x
    shown preview 'NEXT-MILESTONE'
    keys preview / '^number' Enter x
    shown preview '2  *## Tasks'
    keys preview "$finish"
    if [[ "$finish" == Escape ]]; then
        shown preview 'Options restored' bottom
        shown preview '^[+ ]*## Tasks'
        text="$("${TMUX[@]}" capture-pane -p -t preview)"
        [[ "$text" != *NEXT-MILESTONE* ]] || fail 'Escape kept wrap'
    else
        shown preview 'Options kept' bottom
        shown preview '2  *## Tasks'
        shown preview 'NEXT-MILESTONE'
    fi
done
keys preview : 'set nowrap noic' Enter : options Enter C-w w : 'set ic' Enter
keys preview C-w w / '^wrap' Enter x
shown preview 'NEXT-MILESTONE'
keys preview Escape
shown preview 'Options restored' bottom
[[ "$("$BIN" cli cat "$vim/options/wrap")" == 0 ]] || fail 'wrap was kept'
[[ "$("$BIN" cli cat "$vim/options/ignorecase")" == 1 ]] || fail 'ic was lost'
keys preview : options Enter : 'set so=5' Enter C-w w : 'set so=3' Enter
shown preview 'scrolloff: 3' bottom
keys preview C-w w Escape
shown preview 'Options restored' bottom
keys preview : 'set so? ic?' Enter
shown preview 'scrolloff: 3, ignorecase: on' bottom
keys preview : options Enter : 'set tm=500' Enter C-w w : 'set tm=200' Enter
keys preview C-w w : 'set tm=300' Enter
shown preview 'timeoutlen: 300' bottom
keys preview Escape
shown preview 'Options restored' bottom
keys preview : 'set tm? ic?' Enter
shown preview 'timeoutlen: 200, ignorecase: on' bottom
keys preview q a : options Enter
shown preview 'colorscheme: default'
keys preview Escape
shown preview 'Options restored' bottom
[[ "$("$BIN" cli cat "$vim/recording")" == a ]] || fail 'recording stopped'
keys preview q
[[ -z "$("$BIN" cli cat "$vim/recording")" ]] || fail 'recording continued'
keys preview : q Enter
ended preview
[[ "$ENDED" == 0 ]] || fail 'the options preview changed the plan'

# A surviving split still publishes commands through its own path.
start splitpub "$DIR/plans" "$BIN preview.md"
editing splitpub preview.md
first="$("$BIN" cli ls "$vim/windows")"
keys splitpub : split Enter
shown splitpub '────────'
keys splitpub C-w w : q Enter : 'set number?' Enter
shown splitpub 'number: off' bottom
survivor="$("$BIN" cli ls "$vim/windows")"
[[ "$survivor" != "$first" && "$survivor" =~ ^[0-9]+$ ]] \
    || fail "closing the original left contexts $survivor"
[[ "$("$BIN" cli cat "$vim/windows/$survivor/options/number")" == 0 ]] \
    || fail "the surviving split lost its number option"
keys splitpub : new Enter
shown splitpub '\[No Name\]  1:1' bottom
keys splitpub : options Enter
shown splitpub 'colorscheme: default'
keys splitpub : q Enter
shown splitpub '\[No Name\]  1:1' bottom
keys splitpub : q Enter
editing splitpub preview.md
keys splitpub : q Enter
ended splitpub
[[ "$ENDED" == 0 ]] || fail "the surviving split did not quit"

# --- a Fipe game over a Buffer and a runaway bound resolver -----------
mkdir -p "$DIR/tetromino" "$DIR/tetromino-home/reovim"
printf 'buffer stays\n' > "$DIR/tetromino/f"
cp "$DIR/tetromino/f" "$DIR/tetromino/original"
cat > "$DIR/tetromino/runaway.fipe" <<'EOF'
use client.resolver
use client.keyboard
pub resolve: resolver.Input -> resolver.Outcome = input => resolve input
pub spin: Rd<()> -> resolver.Outcome = cwd => {
    press = keyboard.Press { key: 122, when: 0, source: cwd }
    resolve (resolver.Input { press, origin: 0, released: False })
}
EOF
{
    printf 'load -l /module/fs/root%s\n' "$GAME_SOURCE"
    printf 'load -l /module/fs/root%s/tetromino/runaway.fipe\n' "$DIR"
    # Space is the game's immediate drop, so give the leader its own key.
    printf '%s\n' 'set leader=\'
    printf 'bind g tetromino.start ()\n'
    printf 'bind h tetromino.play "left"\n'
    printf 'bind l tetromino.play "right"\n'
    printf 'bind k tetromino.play "rotate"\n'
    printf 'bind j tetromino.play "down"\n'
    printf 'bind <Space> tetromino.play "drop"\n'
    printf 'bind q tetromino.play "quit"\n'
    printf 'bind z runaway.spin (resource ".")\n'
} > "$DIR/tetromino-home/reovim/init"
start game "$DIR/tetromino" \
    "XDG_CONFIG_HOME='$DIR/tetromino-home' $BIN f"
editing game f
game_buffer=/session/1/client/1/self/dev/buffers/0
unchanged_game() {
    cmp -s "$DIR/tetromino/original" \
        <("$BIN" cli cat "$game_buffer") \
        || fail "the Fipe game changed the Buffer"
    cmp -s "$DIR/tetromino/original" "$DIR/tetromino/f" \
        || fail "the Fipe game changed the file"
}
keys game g
shown game TETROMINO
shown game '^|...@@@@...|'
unchanged_game
keys game h
shown game '^|..@@@@....|'
keys game l k
shown game '^|.....@....|'
keys game Space
shown game '^|.....#....|'
# Keep a capture available on failure, including both active and locked blocks.
"${TMUX[@]}" capture-pane -p -t game > "$DIR/tetromino/game-pane"
unchanged_game
keys game q
shown game 'buffer stays'
unchanged_game

# An explicit cwd resource gives the looping resolver a valid Input
# without editing the Buffer.
keys game z
shown game 'runaway:'
"$BIN" cli dmesg > "$DIR/tetromino/dmesg"
grep -q '/self/vim .*runaway:.*budget is exhausted' "$DIR/tetromino/dmesg" \
    || fail "the bound resolver's Fault is absent from dmesg"
"${TMUX[@]}" capture-pane -p -t game > "$DIR/tetromino/fault-pane"
keys game i X Escape
shown game Xbuffer
[[ "$("$BIN" cli cat "$game_buffer")" == 'Xbuffer stays' ]] \
    || fail "the next editing key after the Fault was not answered"
"${TMUX[@]}" capture-pane -p -t game > "$DIR/tetromino/recovered-pane"
keys game u
unchanged_game
keys game ':wq' Enter
ended game
[[ "$ENDED" == 0 ]] || fail "the Fipe game pane did not quit"
cmp -s "$DIR/tetromino/original" "$DIR/tetromino/f" \
    || fail "writing after the Fipe game changed the file"

# Each read starts an asynchronous job. Retain its completed value.
CLIPBOARD_TEXT=
clipboard_equals() {
    local path="$1" expected="$2" socket="${3:-}" actual i
    local -a args=(cli)
    [[ -z "$socket" ]] || args+=(--socket "$socket")
    args+=(cat "$path")
    for ((i = 0; i < 400; i++)); do
        if actual="$("$BIN" "${args[@]}" 2> "$DIR/clipboard-error")" \
            && [[ "$actual" == "$expected" ]]; then
            CLIPBOARD_TEXT="$actual"
            return
        fi
        sleep 0.01
    done
    fail "clipboard job did not produce the expected fixture value"
}

# An immediate q belongs to the directory, except when recording.
start kind "$DIR" "$BIN plan-copy"
shown kind '^plan-copy  1:1  \[readonly\]' bottom
check_kind_preset
keys kind j Enter
shown kind 'plan-copy .*Plan the launch$'
keys kind Space s C 'Close the listing'
shown kind 'No matches'
keys kind Escape q a C-w h
shown kind '^\*plan-copy '
[[ "$("$BIN" cli cat "$vim/recording")" == a ]] || fail 'lost recording'
keys kind q j
shown kind '^plan-copy  3:1  \[readonly\]' bottom
[[ -z "$("$BIN" cli cat "$vim/recording")" ]] || fail 'still recording'
keys kind Space s C 'Close the listing'
shown kind ':quit  q  Close the listing'
keys kind Escape q
shown kind '^+\?Plan the launch$'
keys kind q a i x Escape q @ a
shown kind '^+\?xxPlan the launch$'
keys kind Space e
shown kind 'plan-copy .*xxPlan the launch$'
keys kind ':qa!' Enter
ended kind
[[ "$ENDED" == 0 ]] || fail 'directory binding journey did not quit'

# A directory stays beside successive files, and its path reopens the file.
start treeplans "$DIR" "$BIN plan-copy"
shown treeplans '^plan-copy  1:1  \[readonly\]' bottom
keys treeplans j Enter
shown treeplans 'plan-copy .*Plan the launch$'
keys treeplans Space e j Enter
shown treeplans 'plan-copy .*Finish the checklist$'
keys treeplans Space e Space e
shown treeplans '^Finish the checklist$'
keys treeplans Space e
shown treeplans 'plan-copy .*Finish the checklist$'
keys treeplans j Space y
shown treeplans "Copied $DIR/plan-copy/launch.md" bottom
clipboard_equals /session/1/client/1/self/dev/clipboard \
    "$DIR/plan-copy/launch.md"
pasted="$CLIPBOARD_TEXT"
keys treeplans : q a Enter
ended treeplans
[[ "$ENDED" == 0 ]] || fail "the copied plan listing did not quit"
start pastedplan "$DIR" "$BIN '$pasted'"
shown pastedplan '^Plan the launch$'
editing pastedplan launch.md
keys pastedplan : q Enter
ended pastedplan
[[ "$ENDED" == 0 ]] || fail "the pasted plan did not quit"

# --- the point, and <Leader>y that shares it -------------------------
# `point` prints where the cursor or the selection is, in the grammar
# a compiler, a grep and this editor all read. The key is a binding
# like any other: an error-preserving point match writes the clipboard.
# This pane's init sets the leader to backslash,
# and `<Leader>p` shows the same road to a file, which every machine
# has where a clipboard tool is not always there.
mkdir -p "$DIR/point"
seq -f 'line-%02g' 20 > "$DIR/point/README.md"
mkdir -p "$DIR/point-home/reovim"
{
    printf '%s\n' 'set leader=\'
    printf 'bind <Leader>p point | { Ok t => Ok (t | put '
    printf '/module/fs/root%s/point/out), Err e => Err e }\n' "$DIR"
} > "$DIR/point-home/reovim/init"
: > "$DIR/point/out"
start point "$DIR/point" "XDG_CONFIG_HOME='$DIR/point-home' $BIN README.md"
editing point README.md
pself=/session/1/client/1/self
keys point 1 2 G
[[ "$("$BIN" cli cat "$pself/vim/point")" == "$DIR/point/README.md:12" ]] \
    || fail "the cell says $("$BIN" cli cat "$pself/vim/point")"

# A binding from normal mode, and one from visual, whose line runs
# over `'<,'>` as nvim's `:` from a selection does.
keys point '\' p
holds "$DIR/point/out" "$DIR/point/README.md:12"
keys point V 2 j '\' p
holds "$DIR/point/out" "$DIR/point/README.md:12-14"

# The default point-copy binding retains an explicit clipboard job.
tool=no
for name in wl-copy xclip xsel pbcopy; do
    command -v "$name" > /dev/null 2>&1 && tool=yes
done
if [[ "$tool" == yes ]]; then
    keys point 1 2 G '\' y
    clipboard_equals "$pself/dev/clipboard" "$DIR/point/README.md:12"
    keys point V 2 j '\' y
    clipboard_equals "$pself/dev/clipboard" "$DIR/point/README.md:12-14"
else
    printf 'smoke.sh: no clipboard tool on PATH; <Leader>y not checked\n'
fi
keys point : q Enter
ended point
[[ "$ENDED" == 0 ]] || fail "the point pane did not quit"

# --- the locator after the path, and the way back to it --------------
# The point is a round trip: what `point` writes, `reovim FILE:LOCATOR`
# opens again, and so do `:e FILE:LOCATOR` and `gF` over such text. The
# app splits the name once and reads no more of it; the locator is the
# view's, which says so when it cannot read one.
mkdir -p "$DIR/locator"
seq -f 'line-%02g' 20 > "$DIR/locator/README.md"
printf 'one\ntwo\nthree\n' > "$DIR/locator/other.md"
start locator "$DIR/locator" "$BIN README.md:12"
editing locator README.md
shown locator 'README.md  12:1  r'
lself=/session/1/client/1/self
[[ "$("$BIN" cli cat "$lself/vim/point")" == "$DIR/locator/README.md:12" ]] \
    || fail "the entry landed at $("$BIN" cli cat "$lself/vim/point")"

# `:e FILE:LOCATOR` is the same door, the same split.
keys locator : e Space R E A D M E . m d : 1 4 Enter
shown locator 'README.md  14:1  r'
[[ "$("$BIN" cli cat "$lself/vim/point")" == "$DIR/locator/README.md:14" ]] \
    || fail "the edit landed at $("$BIN" cli cat "$lself/vim/point")"

# A locator no view of text can read: the file opens all the same.
keys locator : e Space R E A D M E . m d : p x 1 2 , 3 4 Enter
shown locator 'E: invalid locator: px12,34'

# `gF` over a line the pane itself writes.
keys locator g g O o t h e r . m d : 3 : 2 Escape 0
keys locator g F
shown locator 'other.md  3:2  r'
# `:qa!`, the `gF` above having left README.md modified behind it.
keys locator : q a ! Enter
ended locator
[[ "$ENDED" == 0 ]] || fail "the locator pane did not quit"

# Follow a plain Markdown citation and return to its source line.
printf '%s\n' 'Read next:' '`other.md:3`' > "$DIR/locator/cite.md"
start cite "$DIR/locator" "$BIN cite.md"
editing cite cite.md
keys cite j g d
shown cite 'other.md  3:1  r'
keys cite C-o
shown cite 'cite.md  2:1  r'
keys cite : q Enter
ended cite
[[ "$ENDED" == 0 ]] || fail "the citation pane did not quit"

# A quoted home reference reaches the editor exactly as typed.
start range "$DIR" "HOME='$DIR/locator' $BIN '~/README.md:12-14'"
editing range README.md
shown range 'README.md  12:1'
[[ "$("$BIN" cli cat "$lself/vim/mode")" == 'visual line' ]] \
    || fail "the range did not open in linewise Visual"
keys range : p o i n t Enter
shown range '~/README.md:12-14'
keys range : q Enter
ended range
[[ "$ENDED" == 0 ]] || fail "the range pane did not quit"

# Copy three lines under HOME and follow the reference pasted from Vim's
# unnamed register. The editor's empty PATH has no clipboard executable.
mkdir "$DIR/no-tools"
: > "$DIR/locator/paste.md"
start copy "$DIR/locator" "HOME='$DIR/locator' PATH='$DIR/no-tools' \
    $BIN README.md"
editing copy README.md
keys copy j V 2 j Space y
keys copy : e Space paste.md Enter
editing copy paste.md
keys copy p
shown copy '~/README.md:2-4'
keys copy 0 g F
shown copy 'README.md  2:1  r'
[[ "$("$BIN" cli cat "$lself/vim/mode")" == 'visual line' ]] \
    || fail "the copied range did not reopen in linewise Visual"
[[ "$("$BIN" cli cat "$lself/vim/point")" == '~/README.md:2-4' ]] \
    || fail "the reopened selection differs from the copied lines"
keys copy Escape : q a ! Enter
ended copy
[[ "$ENDED" == 0 ]] || fail "the reference-copy pane did not quit"

# --- missing syntax module or parser --------------------------------
# Neither an install hint nor a missing decoration can consume a key.
syntax_history() {
    local pane="$1" message="$2" history
    history="$("$BIN" cli cat "$lself/notifications/history")"
    [[ "$(grep -Fxc "dev [info] $message" <<< "$history")" == 1 ]] || \
        fail "$pane expected one syntax notice: $history"
    [[ "$history" != *"syntax.open:"* ]] || fail "$pane raw warning: $history"
}
mkdir -p "$DIR/syntax-missing/data"
printf 'fn main() {}\n' > "$DIR/syntax-missing/main.rs"
printf '# Plan\n' > "$DIR/syntax-missing/plan.md"
plain="env -u REOVIM_SYNTAX_MODULE -u REOVIM_SYNTAX_PARSER_DIR"
plain+=" XDG_DATA_HOME='$DIR/syntax-missing/data' $BIN"
start bare "$DIR/syntax-missing" "$plain main.rs"
hint='syntax module missing for rust: scripts/syntax-install.sh rust'
shown bare "$hint"
syntax_history bare "$hint"
keys bare Space w '|' Escape : e Space p l a n . m d Enter
shown bare 'syntax module missing for markdown: scripts/syntax-install.sh'
keys bare C-h Space w l Escape A '!' Escape : w Enter
holds "$DIR/syntax-missing/plan.md" '# Plan!'
keys bare C-h A '!' Escape : w Enter
holds "$DIR/syntax-missing/main.rs" 'fn main() {}!'
keys bare : q a Enter
ended bare
[[ "$ENDED" == 0 ]] || fail 'the Markdown pane without syntax did not quit'

# Load just the module from the private data directory. The Rust parser
# path stays in dmesg; opening a second Rust file must not repeat the hint.
site="$DIR/syntax-missing/data/reovim"
mkdir -p "$site/lib"
cp "${REOVIM_SYNTAX_MODULE:-$ROOT/target/syntax.rvm}" "$site/lib/syntax.rvm"
printf 'fn second() {}\n' > "$DIR/syntax-missing/second.rs"
start grammar "$DIR/syntax-missing" "$plain main.rs"
hint='no usable parser for rust: scripts/syntax-install.sh rust'
shown grammar "$hint"
syntax_history grammar "$hint"
keys grammar : e Space s e c o n d . r s Enter
shown grammar 'fn second() {}'
syntax_history grammar "$hint"
diagnostics="$("$BIN" cli dmesg -t -l info)"
[[ "$diagnostics" == *"$site/site/parser/rust.so"* ]] || \
    fail 'missing parser path absent from the info log'
keys grammar : q a Enter
ended grammar
[[ "$ENDED" == 0 ]] || fail 'the pane without a Rust grammar did not quit'

# --- the Language role, over the installed native syntax payload -----
language_capture() {
    local name="$1" phase="$2" file="$DIR/language/$1-$2"
    "${TMUX[@]}" capture-pane -p -t "$name" > "$file.txt"
    "${TMUX[@]}" capture-pane -e -p -t "$name" > "$file.ansi"
    printf 'smoke.sh: language capture %s %s\n' "$name" "$phase"
    cat "$file.ansi"
}

language_colours() {
    local name="$1" i file="$DIR/language/$1-colours.ansi"
    for ((i = 0; i < 200; i++)); do
        "$BIN" cli --socket "$DIR/$name.sock" --color=always capture \
            /session/1/client/1/self/dev/display/0/text > "$file"
        if grep -qF $'\033[1;39mfn' "$file" \
            && grep -qF $'\033[38;2;179;246;192m"syntax words"' "$file" \
            && grep -qF $'\033[38;2;155;158;164m// grammar comment' "$file"
        then
            language_capture "$name" painted
            return
        fi
        sleep 0.01
    done
    fail "$name lacks keyword, string or comment paint"
}

language_role() {
    local source="$ROOT/plugins/vim/host/tests/syntax_role/role.rs"
    local module="${REOVIM_SYNTAX_MODULE:-$ROOT/target/syntax.rvm}"
    local parsers="${REOVIM_SYNTAX_PARSER_DIR:-$ROOT/target/syntax/site/parser}"
    local command="REOVIM_SYNTAX_MODULE='$module'"
    command+=" REOVIM_SYNTAX_PARSER_DIR='$parsers' $BIN"
    [[ -f "$module" && -f "$parsers/rust.so" ]] \
        || fail 'Language smoke needs the installed pinned syntax payload'
    mkdir -p "$DIR/language"
    cp "$source" "$DIR/language/role.rs"
    start lang-rust "$DIR/language" \
        "$command --socket $DIR/lang-rust.sock role.rs"
    editing lang-rust role.rs
    language_colours lang-rust
    keys lang-rust g g d i f
    keys lang-rust : w Enter
    shown lang-rust '^type Alias = Vec;$'
    holds "$DIR/language/role.rs" \
        "$(sed '/^    /d' "$source")"
    grep -q '^fn language_role() {' "$DIR/language/role.rs" \
        || fail 'dif removed the function instead of its body'
    if grep -qE 'let message|consume\(message\)' "$DIR/language/role.rs"
    then
        fail 'dif left function body statements'
    fi
    language_capture lang-rust function-inner
    keys lang-rust u : w Enter
    holds "$DIR/language/role.rs" "$(cat "$source")"
    cmp -s "$source" "$DIR/language/role.rs" \
        || fail 'undo did not restore the function body'
    keys lang-rust G '$' i '<'
    shown lang-rust '^type Alias = Vec<>;$'
    language_capture lang-rust owed-angle
    keys lang-rust '>' Escape : w Enter
    sed 's/Vec;/Vec<>;/' "$source" > "$DIR/language/paired.rs"
    holds "$DIR/language/role.rs" "$(cat "$DIR/language/paired.rs")"
    cmp -s "$DIR/language/paired.rs" "$DIR/language/role.rs" \
        || fail 'the typed closer did not step over the owned angle'
    keys lang-rust u : w Enter
    holds "$DIR/language/role.rs" "$(cat "$source")"
    cmp -s "$source" "$DIR/language/role.rs" \
        || fail 'one undo did not remove the generated pair'
    keys lang-rust : q Enter
    ended lang-rust
    [[ "$ENDED" == 0 ]] || fail 'the Rust language pane did not quit'

    {
        printf '# Language role\n\n```rust\n'
        cat "$source"
        printf '```\n\n**bold**\nshared point\n\n```html\n\n```\n'
    } > "$DIR/language/README.md"
    cp "$DIR/language/README.md" "$DIR/language/original.md"
    local tools="$DIR/language/clipboard-tools"
    local clipboard="$DIR/language/clipboard"
    mkdir -p "$tools"
    printf "#!/bin/sh\ncat > '%s'\n" "$clipboard" > "$tools/wl-copy"
    printf "#!/bin/sh\ncat '%s'\n" "$clipboard" > "$tools/wl-paste"
    chmod +x "$tools/wl-copy" "$tools/wl-paste"
    : > "$clipboard"
    command="PATH='$tools:$PATH' $command"
    start lang-md "$DIR/language" \
        "$command --socket $DIR/lang-md.sock README.md"
    editing lang-md README.md
    # The same Rust foregrounds/attributes over the raw-block colour.
    language_colours lang-md
    echo 'smoke.sh: fence retains standalone Rust token colours'
    shown lang-md '^bold$'
    shown lang-md '^rust$'
    local screen="$DIR/language/markdown-role.ansi"
    local self=/session/1/client/1/self
    "$BIN" cli --socket "$DIR/lang-md.sock" --color=always capture \
        "$self/dev/display/0/text" > "$screen"
    grep -qF $'\033[1;39m# Language role' "$screen" \
        || fail 'the role heading lacks its colour'
    grep -qF $'\033[1mbold' "$screen" || fail 'the role text is not bold'
    keys lang-md 1 1 G
    shown lang-md '^\*\*bold\*\*$'
    keys lang-md 1 2 G Space y
    shown lang-md '^bold$'
    shown lang-md '^Language role$'
    holds "$clipboard" "$DIR/language/README.md:12"
    local point="$DIR/language/README.md:12"
    clipboard_equals "$self/dev/clipboard" "$point" "$DIR/lang-md.sock"
    [[ "$("$BIN" cli --socket "$DIR/lang-md.sock" cat "$self/vim/point")" \
        == "$point" ]] || fail 'the copied point differs from its cell'
    language_capture lang-md markdown-role
    keys lang-md : w Enter
    shown lang-md written bottom
    holds "$DIR/language/README.md" "$(cat "$DIR/language/original.md")"
    cmp -s "$DIR/language/original.md" "$DIR/language/README.md" \
        || fail 'saving the decorated Markdown role changed its source'
    keys lang-md g g 7 j '$' i '<'
    shown lang-md '^type Alias = Vec<>;$'
    language_capture lang-md rust-fence-angle
    keys lang-md '>' Escape u
    keys lang-md G k 0 i '<'
    shown lang-md '^<></>$'
    keys lang-md p
    shown lang-md '^<p></p>$'
    language_capture lang-md html-fence-pair
    keys lang-md '>' Escape : w Enter
    sed '/^```html$/,$s/^$/<p><\/p>/' "$DIR/language/original.md" \
        > "$DIR/language/paired.md"
    holds "$DIR/language/README.md" "$(cat "$DIR/language/paired.md")"
    cmp -s "$DIR/language/paired.md" "$DIR/language/README.md" \
        || fail 'the injected HTML pair or Rust-fence undo was wrong'
    keys lang-md : q Enter
    ended lang-md
    [[ "$ENDED" == 0 ]] || fail 'the Markdown language pane did not quit'
    echo 'smoke.sh: Language paint, objects and injected pairs hold'
    local locator="${point#"$DIR/language/"}"
    [[ "$locator" == README.md:12 ]] || fail 'the role locator changed'
    start md-point "$DIR/language" \
        "$command --socket $DIR/md-point.sock '$locator'"
    editing md-point README.md
    shown md-point 'README.md  12:1  r'
    shown md-point '^shared point$'
    [[ "$("$BIN" cli --socket "$DIR/md-point.sock" cat "$self/vim/point")" \
        == "$point" ]] || fail 'the Markdown role reference did not reopen'
    language_capture md-point reopened-point
    keys md-point : q Enter
    ended md-point
    [[ "$ENDED" == 0 ]] || fail 'the reopened Markdown pane did not quit'
    echo 'smoke.sh: Markdown role paint, save and point round trip hold'
}
language_role

mkdir -p "$DIR/md"
{
    printf '# Heading\n\n'
    printf 'a **bold** word\n\n'
    printf '```rust\nlet x = 1;\n```\n'
} > "$DIR/md/README.md"
cp "$DIR/md/README.md" "$DIR/md/was"
# Isolate decoration assertions from the installed highlight theme queries.
md_module="${REOVIM_SYNTAX_MODULE:-$ROOT/target/syntax.rvm}"
md_parsers="${REOVIM_SYNTAX_PARSER_DIR:-$ROOT/target/syntax/site/parser}"
mkdir -p "$DIR/md-site/parser" "$DIR/md-site/queries"
for language in markdown markdown_inline; do
    cp "$md_parsers/$language.so" "$DIR/md-site/parser/"
    cp -R "$md_parsers/../queries/$language" "$DIR/md-site/queries/"
    : > "$DIR/md-site/queries/$language/highlights.scm"
done
md_command="REOVIM_SYNTAX_MODULE='$md_module'"
md_command+=" REOVIM_SYNTAX_PARSER_DIR='$DIR/md-site/parser' $BIN"
start md "$DIR/md" "$md_command README.md"
editing md README.md
mdself=/session/1/client/1/self
# What the tui drew, each run in its own SGR, as `capture` paints it.
# The escapes are the point here, so the colour is asked for: a pipe
# gets none by default.
coloured() {
    "$BIN" cli --color=always capture "$mdself/dev/display/0/text"
}
# One run's escape and the text it opens, for a fixed-string match.
sgr() {
    printf '\033[%sm%s' "$1" "$2"
}
# The cursor starts on the heading, so that row shows its hashes and
# every other row shows none of its markers.
shown md '^# Heading$'
shown md '^a bold word$'
shown md '^rust$'
coloured | grep -qF "$(sgr '1;39' Heading)" || fail 'the heading is plain'
coloured | grep -qF "$(sgr 1 bold)" || fail 'bold is not bold'
coloured | grep -qF "$(sgr '38;2;140;248;247' 'let x = 1;')" \
    || fail 'no raw-block colour'
# Down onto the bold line: its markers come back and the heading's go.
keys md j j
shown md '^a \*\*bold\*\* word$'
shown md '^Heading$'
keys md : w Enter
keys md : q Enter
ended md
[[ "$ENDED" == 0 ]] || fail "the markdown pane did not quit"
cmp -s "$DIR/md/README.md" "$DIR/md/was" || fail ":w moved the bytes"

# --- the : line uses the declared line service -----------------------
# Non-Vim heads run through exec.line at /self/vim, from the directory
# the file is in: `:ls`
# lists that directory in a bottom window and `:pwd` says where it stands.
mkdir -p "$DIR/words"
echo a > "$DIR/words/alpha"
echo one > "$DIR/words/note"
start words "$DIR/words" "$BIN note"
editing words note
echo spaced > "$DIR/words/my file"
keys words : c a t Space '"' m y Space f i l e '"' Enter
shown words 'spaced'
[[ "$("$BIN" cli cat "/module/fs/root$DIR/words/my file")" == spaced ]] \
    || fail "process cli did not read a quoted path"
keys words : l s Enter
shown words "^alpha$"
shown words "^my file$"
shown words "^note$"
keys words q
editing words note
keys words q a : l s Enter
shown words '^alpha$'
keys words Escape
shown words '^note  1:1  r[0-9][0-9]* .*recording @a' bottom
keys words q
shown words '^note  1:1  r[0-9][0-9]* All *$' bottom
keys words ':help | put ../help-expected' Enter
keys words : h e l p Enter
shown words '^DiagnosticNext  *Move to the next current diagnostic'
keys words '"' z y G
help_rows="$("$BIN" cli cat /session/1/client/1/self/vim/registers/z)"
[[ "$help_rows" == "$(cat "$DIR/help-expected")" ]] \
    || fail ":help lost rows in the listing"
keys words G
shown words '^xit \[path\]  *Write the current draft if needed and quit\.'
keys words q
shown words '^note  1:1  r[0-9][0-9]*' bottom
keys words : p w d Enter
shown words "^/module/fs/root$DIR/words$" bottom
: > "$DIR/words/f"
keys words : l s " " / m o d u l e " " "|" " " p u t " " f Enter
shown words "note  1:1  r1 All *$"
# The process cli's turn at the same line, while this editor holds the
# socket it reaches.
: > "$DIR/f"
"$BIN" cli ls /module '|' put "/module/fs/root$DIR/f"
keys words : q Enter
ended words
[[ "$ENDED" == 0 ]] || fail ":q after a shell line did not quit"

# --- one line, three hosts, one file --------------------------------
# `ls /module | put f` from `reovim cli`, from the cli buffer and from
# Vim's `:` line: evaluation Show renders plain data for no screen
# at all, so neither the buffer's color nor anyone's width reaches the
# target, where 01.8 left the escapes in.
module_names=$'coreutils\nelf\nfs\ngit\nhex\nsearch\nspell\nsysutils\ntext'
for host in "$DIR/f" "$DIR/shell/f" "$DIR/words/f"; do
    [[ "$(cat "$host")" == "$module_names" ]] \
        || fail "$host holds $(tr '\n' ' ' < "$host")"
done

# --- Tab on the : line: the name expanded, its usage line, the menu --
# A token only one declared name begins is expanded to that name and
# the usage line its declaration gives stands in the status row. `:w`
# matches several names, with Vim's commands before `watch` under `/bin`.
# The wildmenu opens with `write` current
# and the line holding it; Tab walks to the next. Enter on the expanded
# line runs it, which writes.
start tab "$DIR/words" "$BIN note"
editing tab note
keys tab : w r Tab
shown tab "^:write   write \[path\]" bottom
keys tab Escape : q u Tab
shown tab "^:quit   quit" bottom
keys tab Escape i x Escape : w Tab
shown tab "^:write   \[write\]  wq  wall  wqall  watch" bottom
keys tab Tab
shown tab "^:wq   write  \[wq\]  wall  wqall  watch" bottom
keys tab Escape : w Tab Enter
editing tab note
keys tab : q Enter
ended tab
[[ "$ENDED" == 0 ]] || fail ":q after Tab did not quit"
[[ "$(cat "$DIR/words/note")" == xone ]] || fail "Tab then Enter did not write"

# --- Tab past the name: the argument from the tree -------------------
# A path half typed after a name is completed from the tree the editor
# works over, and the name is written out with it. The space a
# completed file gets is where the next token begins, which is where
# the `x`
# lands; tmux would not show it at the end of the row.
mkdir -p "$DIR/wild"
: > "$DIR/wild/Cargo.toml"
echo one > "$DIR/wild/note"
start wild "$DIR/wild" "$BIN note"
editing wild note
keys wild : w " " C a Tab
shown wild "^:write Cargo.toml" bottom
keys wild x
shown wild "^:write Cargo.toml x" bottom
keys wild Escape : q Enter
ended wild
[[ "$ENDED" == 0 ]] || fail ":q after the argument Tab did not quit"

# --- no file: an unnamed buffer, E32 on :w, nothing written ---------
start unnamed "$DIR" "$BIN"
editing unnamed '\[No Name\]'
check_kind_preset
keys unnamed i "hi" Escape : w Enter
shown unnamed "E32: No file name"
keys unnamed : q ! Enter
ended unnamed
[[ "$ENDED" == 0 ]] || fail "the unnamed buffer did not quit"
[[ ! -e "$DIR/[No Name]" && ! -e "$DIR/No Name" ]] \
    || fail "the unnamed buffer wrote a file"

# --- :w NAME from an unnamed buffer names it -------------------------
start named "$DIR" "$BIN"
editing named '\[No Name\]'
keys named i "hi" Escape : w " " n o t e Enter
editing named note
keys named : q Enter
ended named
[[ "$ENDED" == 0 ]] || fail ":w NAME then :q failed"
[[ "$(cat "$DIR/note")" == hi ]] || fail ":w NAME did not write"

# An attempted write onto a loaded file preserves both buffers.
printf 'one\n' > "$DIR/u.txt"
start loaded "$DIR" "$BIN u.txt"
editing loaded u.txt
keys loaded : new Enter i N Escape : 'w u.txt' Enter
shown loaded 'E139: File is loaded in another buffer' bottom
[[ $(cat "$DIR/u.txt") == one ]] || fail 'replaced a loaded file'
ln -s u.txt "$DIR/loaded-alias"
keys loaded : 'w! loaded-alias'
shown loaded ':w! loaded-alias' bottom
keys loaded Enter
shown loaded 'E139: File is loaded in another buffer' bottom
[[ $(cat "$DIR/u.txt") == one ]] || fail 'a link replaced a loaded file'
keys loaded o MORE Escape : close Enter
editing loaded u.txt
keys loaded : qa Enter
shown loaded 'E37: No write' bottom
shown loaded '^MORE$'
keys loaded : 'qa!' Enter
ended loaded
[[ "$ENDED" == 0 ]] || fail 'forced quit after recovering the draft failed'

# Editing through either link keeps the loaded draft and its own source.
ln "$DIR/u.txt" "$DIR/loaded-hard"
start aliases "$DIR" "$BIN u.txt loaded-hard"
editing aliases u.txt
keys aliases i KEPT Escape : 'e loaded-alias' Enter
keys aliases A EDIT Escape : 'x loaded-hard' Enter
ended aliases
[[ "$ENDED" == 0 ]] || fail 'the write through a loaded alias did not quit'
holds "$DIR/u.txt" 'KEPToneEDIT'

# Retargeting a directory link leaves its loaded draft on the old contents.
mkdir -p "$DIR/relink/v1" "$DIR/relink/v2"
printf 'version1\n' > "$DIR/relink/v1/conf"
printf 'version2\n' > "$DIR/relink/v2/conf"
ln -s v1 "$DIR/relink/cur"
start relink "$DIR/relink" "$BIN cur/conf"
shown relink '^version1$'
ln -sfn v2 "$DIR/relink/cur"
keys relink : 'e v2/conf' Enter
shown relink '^version2$'
keys relink A X Escape : 'wq!' Enter
ended relink
[[ "$ENDED" == 0 ]] || fail 'writing the new target failed'
holds "$DIR/relink/v2/conf" 'version2X'
holds "$DIR/relink/v1/conf" 'version1'

# Outside edits must survive a write until the user explicitly forces it.
printf 'original plan\n' > "$DIR/plan-guard.md"
sized guard "$DIR" 132 24 "$BIN plan-guard.md"
editing guard plan-guard.md
keys guard ggO 'USER LINE' Escape
shown guard '^USER LINE'
printf 'AGENT APPENDED\n' >> "$DIR/plan-guard.md"
keys guard : w Enter
shown guard 'changed since reading it!!! (add ! to override)' bottom
[[ $(cat "$DIR/plan-guard.md") == $'original plan\nAGENT APPENDED' ]] \
    || fail 'write lost the outside edit'
keys guard : 'w!' Enter
shown guard 'written' bottom
[[ $(cat "$DIR/plan-guard.md") == $'USER LINE\noriginal plan' ]] \
    || fail 'forced write did not save the draft'
keys guard : q Enter
ended guard
[[ "$ENDED" == 0 ]] || fail 'saved plan did not quit'

# An outside edit can be recovered after a refused write.
mkdir "$DIR/reload"
plan="$DIR/reload/plan.md"
printf 'plan start\n' > "$plan"
sized reload "$DIR/reload" 132 24 "$BIN plan.md"
editing reload plan.md
printf 'first outside line\n' >> "$plan"
keys reload : checktime Enter
shown reload 'first outside line$'
shown reload '"plan.md" changed on disk, reloaded' bottom
keys reload ggA ' abandoned' Escape
shown reload 'plan start abandoned$'
printf 'second outside line\n' >> "$plan"
keys reload : w Enter
shown reload 'changed since reading it!!! (add ! to override)' bottom
keys reload : 'e!' Enter
shown reload 'second outside line$'
keys reload ggA ' kept' Escape : w Enter
shown reload 'written' bottom
expected=$'plan start kept\nfirst outside line\nsecond outside line'
[[ $(cat "$plan") == "$expected" ]] || fail 'reloaded plan lost an edit'
rm "$plan"
keys reload : checktime Enter
shown reload '"plan.md": file gone' bottom
keys reload : w Enter
shown reload 'written' bottom
[[ $(cat "$plan") == "$expected" ]] || fail 'removed plan not recreated'
keys reload : q Enter
ended reload
[[ "$ENDED" == 0 ]] || fail 'reloaded plan did not quit'

# --- suspend joins the input reader; resume starts a fresh one ------
input_reader() {
    local task name
    for task in /proc/"$1"/task/*/comm; do
        [[ -r "$task" ]] || continue
        read -r name < "$task"
        [[ "$name" == reovim-input ]] && return 0
    done
    return 1
}

printf 'one\n' > "$DIR/suspended"
start suspended "$DIR" "$BIN suspended"
editing suspended suspended
SUSPENDED_PID="$(pgrep -f "^$BIN suspended\$")"
input_reader "$SUSPENDED_PID" || fail "the input reader did not start"
kill -TSTP "$SUSPENDED_PID"
for ((i = 0; i < 400; i++)); do
    [[ "$(ps -o stat= -p "$SUSPENDED_PID")" == T* ]] && break
    sleep 0.005
done
[[ "$(ps -o stat= -p "$SUSPENDED_PID")" == T* ]] \
    || fail "the editor did not suspend"
if input_reader "$SUSPENDED_PID"; then
    fail "an input reader survived terminal suspension"
fi
tty="$("${TMUX[@]}" display -p -t suspended '#{pane_tty}')"
stty -F "$tty" -a > "$DIR/suspend-stty"
grep -q ' icanon' "$DIR/suspend-stty" || fail "suspend left the tty raw"
kill -CONT "$SUSPENDED_PID"
SUSPENDED_PID=""
editing suspended suspended
keys suspended i X Escape
shown suspended '^Xone$'
keys suspended : q ! Enter
ended suspended
[[ "$ENDED" == 0 ]] || fail "the resumed editor did not quit normally"
[[ "$(cat "$DIR/suspended")" == one ]] || fail "suspend changed the file"

# --- SIGTERM: the terminal cooked, the file untouched, exit 1 -------
# The tty is read once the editor has let it go and before the pane's
# own shell ends, so this pane has a line of its own; `start` writes
# the code and sleeps, so the line hands the editor's code on and
# neither is written twice.
start term "$DIR" "$BIN other; code=\$?; \
    stty -a > '$DIR/stty'; (exit \$code)"
editing term other
keys term i "zz" Escape
sleep 0.05
pkill -TERM -f "^$BIN other\$"
ended term
[[ "$ENDED" == 1 ]] || fail "SIGTERM did not exit 1"
grep -q ' icanon' "$DIR/stty" || fail "tty left raw after SIGTERM"
alternate="$("${TMUX[@]}" display -p -t term '#{alternate_on}')"
[[ "$alternate" == 0 ]] || fail "alternate screen left on after SIGTERM"
[[ "$(cat "$DIR/other")" == x ]] || fail "SIGTERM wrote the file"

# A refused edit names the requested file and keeps the unsaved text.
mkdir "$DIR/refusals"
printf 'kept\n' > "$DIR/refusals/note"
ln -s loop "$DIR/refusals/loop"
start refusals "$DIR/refusals" "$BIN note"
editing refusals note
keys refusals i unsaved- Escape
shown refusals '^unsaved-kept'
keys refusals ':e loop' Enter
shown refusals 'edit loop: Busy' bottom
keys refusals ':wq' Enter
ended refusals
[[ "$ENDED" == 0 && "$(cat "$DIR/refusals/note")" == unsaved-kept ]] ||
    fail "the refused edit lost its buffer"

# The attached client ends when its Server dies after a successful frame.
for file in recovery oversized undo twice; do
    cp "$DIR/refusals/note" "$DIR/refusals/$file"
done
socket="$DIR/run/severed.sock"
"$BIN" server --root "$DIR/refusals" --socket "$socket" \
    > "$DIR/severed.log" 2>&1 &
SERVER_PID=$!
for ((i = 0; i < 200; i++)); do
    [[ -S "$socket" ]] && break
    sleep 0.01
done
# Corrupt a blocking reply after startup. Relay complete frames and
# close the old upstream on EOF before accepting the reconnect.
start_relay() {
    local name="$1" proxy="$DIR/run/$1.sock" i
    python3 -I - "$proxy" "$socket" "$DIR/garble" "$name" <<'PY' &
import os, socket, sys

def frame(sock):
    size = sock.recv(4, socket.MSG_WAITALL)
    if not size:
        return None
    count = int.from_bytes(size, 'little')
    return size + sock.recv(count, socket.MSG_WAITALL)

def target(request):
    # Skip the size and sequence. The undo is the method 2 Call after u.
    if name in ("undo", "oversized"):
        return request[12:14] == b'\x01\x04' and request[30:32] == b'\x02\0'
    return request[12:14] == b'\x01\x0a'  # Request, Info

path, server, trigger, name = sys.argv[1:]
broken = False
with socket.socket(socket.AF_UNIX) as listener:
    listener.bind(path)
    listener.listen()
    for attempt in range(2):
        client, _ = listener.accept()
        with client, socket.socket(socket.AF_UNIX) as upstream:
            upstream.connect(server)
            while request := frame(client):
                upstream.sendall(request)
                answer = frame(upstream)
                if not broken and target(request) and os.path.exists(trigger):
                    broken = True
                    answer = b'\x01\0\0\0\xff'
                    if name == "oversized":
                        answer = (32 * 1024 * 1024).to_bytes(4, "little")
                elif broken and attempt == 1 and request[12] == 0:  # Connect
                    os.unlink(trigger)
                    if name == "twice":
                        answer = b'\x01\0\0\0\xff'
                client.sendall(answer)
PY
    PROXY_PID=$!
    for ((i = 0; i < 200; i++)); do
        [[ -S "$proxy" ]] && break
        sleep 0.01
    done
    sized "$name" "$DIR" 100 24 "$BIN tui --socket '$proxy' $name"
    shown "$name" '^unsaved-kept'
}

finish_relay() {
    [[ ! -e "$DIR/garble" ]] || fail "no Connect after a broken reply"
    wait "$PROXY_PID"
    unset PROXY_PID
}

start_relay recovery
check_kind_preset "$socket"
touch "$DIR/garble"
notice='Info: invalid server reply, reconnected'
shown recovery "$notice" bottom
errors="$("$BIN" cli --socket "$socket" dmesg -l err)"
[[ "$(grep -Fc "$notice" <<< "$errors")" == 1 ]] ||
    fail "expected one reconnect error in the server log"
keys recovery i again- Escape
shown recovery '^again-unsaved-kept'
keys recovery ':messages' Enter
shown recovery "/sys/log \[err\] $notice"
keys recovery ':qa!' Enter
ended recovery
[[ "$ENDED" == 0 ]] || fail "reconnected editor did not quit"
finish_relay

start_relay oversized
keys oversized i changed- Escape
shown oversized '^changed-unsaved-kept'
touch "$DIR/garble"
keys oversized u
notice='Call: invalid server reply, reconnected'
shown oversized "$notice" bottom
row="$("${TMUX[@]}" capture-pane -p -t oversized | tail -n 1)"
[[ "$(grep -Fo "$notice" <<< "$row" | wc -l)" == 1 ]] ||
    fail "expected one oversized reply error on the row"
shown oversized '^unsaved-kept$'
keys oversized ':messages' Enter
shown oversized "/sys/log \[err\] $notice"
history="$("${TMUX[@]}" capture-pane -p -t oversized)"
errors="$("$BIN" cli --socket "$socket" dmesg -l err)"
[[ "$history" != *"Already at oldest change"* &&
    "$(grep -Fc "/sys/log [err] $notice" <<< "$history")" == 1 &&
    "$(grep -Fo "$notice" <<< "$errors" | wc -l)" == 1 ]] ||
    fail "expected only one oversized reply error in history and log"
keys oversized Escape A after Escape
shown oversized '^unsaved-keptafter$'
keys oversized ':wa' Enter
shown oversized 'written' bottom
[[ "$(cat "$DIR/refusals/oversized")" == unsaved-keptafter ]] ||
    fail "edit after oversized undo reply was not saved"
keys oversized ':qa!' Enter
ended oversized
[[ "$ENDED" == 0 ]] || fail "editor did not quit after oversized reply"
finish_relay

start_relay undo
keys undo i changed- Escape
shown undo '^changed-unsaved-kept'
touch "$DIR/garble"
keys undo u
shown undo '^unsaved-kept'
shown undo 'Call: invalid server reply, reconnected' bottom
keys undo ':messages' Enter
shown undo '/sys/log \[err\] Call: invalid server reply, reconnected'
history="$("${TMUX[@]}" capture-pane -p -t undo)"
[[ "$history" != *"Already at oldest change"* ]] ||
    fail "a broken undo reply was reported as the oldest change"
keys undo ':qa!' Enter
ended undo
[[ "$ENDED" == 0 ]] || fail "editor did not quit after replaying undo"
finish_relay

start_relay twice
touch "$DIR/garble"
ended twice
[[ "$ENDED" == 1 ]] || fail "bad reconnect exited $ENDED"
shown twice 'Info: invalid server reply, link gone'
finish_relay

# An abandoned flush leaves the author's text available for a copy.
printf 'plan\n' > "$DIR/refusals/plan.md"
for name in author peer; do
    start "$name" "$DIR" "$BIN tui --socket '$socket' plan.md"
    shown "$name" '^plan$'
done
keys author i my-
shown author '^my-plan'
keys peer i peer- Escape ':w' Enter
shown peer 'written' bottom
keys author Escape
shown author 'W12:.*:w!.*:e!' bottom
keys author ':w copy.md' Enter
shown author 'written' bottom
holds "$DIR/refusals/copy.md" 'my-plan'
ln -s through.md "$DIR/refusals/alias.md"
printf 'older text\n' > "$DIR/refusals/through.md"
keys author ':w alias.md' Enter
shown author 'E13: File exists' bottom
keys author ':w! alias.md' Enter
shown author 'written' bottom
holds "$DIR/refusals/through.md" 'my-plan'
[[ -L "$DIR/refusals/alias.md" ]] || fail "named copy replaced a link"
holds "$DIR/refusals/plan.md" 'peer-plan'
for name in author peer; do
    keys "$name" ':q!' Enter
    ended "$name"
    [[ "$ENDED" == 0 ]] || fail "$name exited $ENDED"
done

start severed "$DIR" "$BIN tui --socket '$socket' note"
shown severed '^unsaved-kept'
kill -KILL "$SERVER_PID"
wait "$SERVER_PID" 2>/dev/null || true
unset SERVER_PID
ended severed
[[ "$ENDED" == 1 ]] || fail "server loss exited $ENDED"

# --- the terminal gone: the editor goes with it ---------------------
# `kill-session` takes the pty away outright: SIGHUP, not a typed
# command. The editor must take that as the ordinary end SIGTERM and
# SIGHUP already are, writing no core behind it.
start hangup "$DIR" "$BIN other"
editing hangup other
"${TMUX[@]}" kill-session -t hangup
for ((i = 0; i < 100; i++)); do
    pgrep -f "^$BIN other\$" >/dev/null || break
    sleep 0.01
done
if pgrep -f "^$BIN other\$" >/dev/null; then
    fail "the editor outlived its terminal"
fi
core="$(ls "$DIR"/reovim-core.* 2>/dev/null || true)"
[[ -z "$core" ]] || fail "a hangup wrote a core: $core"

# --- recorded keys replay as one undo step --------------------------
mkdir -p "$DIR/macros"
printf 'a\nb\nc\nd\ne\n' > "$DIR/macros/file"
start macros "$DIR/macros" "$BIN file"
editing macros file
keys macros q a A ! Escape j q
shown macros '^a!$'
keys macros 3 @ a
shown macros '^b!$'
shown macros '^c!$'
shown macros '^d!$'
keys macros u
shown macros '^a!$'
shown macros '^b$'
shown macros '^c$'
shown macros '^d$'
keys macros : q ! Enter
ended macros
[[ "$ENDED" == 0 ]] || fail "the macro editor did not quit"

# --- WORD and window motions, and distinct numbered registers --------
mkdir -p "$DIR/numbered"
printf 'one two\nthree four\nfive six\n' > "$DIR/numbered/file"
start numbered "$DIR/numbered" "$BIN file"
editing numbered file
keys numbered d W y y j d d '"' 0 p '"' 1 p L
shown numbered 'file  4:'
keys numbered H
shown numbered 'file  1:'
keys numbered : c a t Space / s e l f / v i m / r e g i s t e r s / 0 Enter
shown numbered '^two$' bottom
shown numbered 'file  1:'
keys numbered : q ! Enter
ended numbered
[[ "$ENDED" == 0 ]] || fail "the numbered-register editor did not quit"

# A 300-cell plan line in a real 60-column window.
mkdir -p "$DIR/overflow"
awk 'BEGIN {
    printf "START"
    for (i = 1; i <= 292; i++) printf "x"
    print "END"
    for (i = 2; i <= 100; i++) print "Plan item " i
}' > "$DIR/overflow/plan"
sized overflow "$DIR/overflow" 60 12 "$BIN plan"
editing overflow plan
shown overflow '^STARTx*›'
shown overflow 'plan  1:1  r[0-9][0-9]* Top' bottom
keys overflow '$'
shown overflow '^‹x*END'
shown overflow 'plan  1:300  r' bottom
keys overflow 0
shown overflow '^STARTx*›'
shown overflow 'plan  1:1  r' bottom
keys overflow 5 0 G
shown overflow 'plan  50:1  r[0-9][0-9]* [0-9][0-9]*%' bottom
keys overflow G
shown overflow 'plan  100:1  r[0-9][0-9]* Bot' bottom
keys overflow : q Enter
ended overflow
[[ "$ENDED" == 0 ]] || fail "the overflow editor did not quit"

# --- a long search goes on a slice a frame, and says how far ---------
# A file far past what one slice covers: the row counts up with no key
# typed, the screen stays live under it, and `<C-c>` ends the wait
# where it stands, unless the match completes before the key arrives.
# An outside Client sees the view under `/self/search` and its progress.
mkdir -p "$DIR/long"
{ seq -f 'line %07g' 645000; echo zzzq; } > "$DIR/long/big"
start long "$DIR/long" "$BIN big"
editing long big
lastrow() {
    "${TMUX[@]}" capture-pane -p -t long | tail -n 1
}
# The line stands in the row as it is typed, a key at a time: typing
# asks for the line's own list and never waits, however long the fill
# of it is. The Enter is the wait, and the row says how far.
keys long /
shown long '^/$' bottom
line=
for key in z z z q; do
    keys long "$key"
    line="$line$key"
    shown long "^/$line\$" bottom
done
keys long Enter
long_complete='^big  645001:1  r[0-9][0-9]* Bot  */zzzq  \[1/1\] *$'
# Wait for Enter's outcome; completion may win before the row is observed.
shown long "%\|$long_complete" bottom
first="$(lastrow)"
[[ "$first" == *%* ]] || grep -q "$long_complete" <<< "$first" \
    || fail "the row shows neither progress nor a match: $first"
lself=/session/1/client/1/self
sought="$("$BIN" cli ls "$lself/search")"
[[ "$sought" == *open* ]] || fail "self/search lists no open: $sought"
view="$(awk '{ print $NF }' <<< "$sought" | grep -x '[0-9][0-9]*' | tail -n 1)"
[[ -n "$view" ]] || fail "self/search names no view: $sought"
numbers="$("$BIN" cli cat "$lself/search/$view/progress" | od -An -tu8)"
filled="$(awk '{ print $1 }' <<< "$numbers")"
whole="$(awk '{ print $2 }' <<< "$numbers")"
[[ -n "$filled" && -n "$whole" && "$filled" -le "$whole" ]] \
    || fail "progress reads '$numbers'"
sleep 0.3
second="$(lastrow)"
[[ "$second" == *%* ]] || grep -q "$long_complete" <<< "$second" \
    || fail "the row shows neither progress nor a match: $second"
[[ "$first" != "$second" ]] || grep -q "$long_complete" <<< "$second" \
    || fail "the row never moved: $first"
keys long C-c
r='r[0-9][0-9]*'
shown long "^big  \(1:1  $r Top\|645001:1  $r Bot\) *$" bottom
[[ "$(lastrow)" != *%* ]] || fail "the row outlived it: $(lastrow)"
keys long : q Enter
ended long
[[ "$ENDED" == 0 ]] || fail "the long pane did not quit"

# --- which match, and of how many ------------------------------------
# The row says which match the cursor is on and of how many, as nvim's
# `searchcount()` says it, the lead being the way the search went; it
# goes at the next key.
mkdir -p "$DIR/count"
printf 'the a\nb the\nthe c\n' > "$DIR/count/three"
start count "$DIR/count" "$BIN three"
editing count three
keys count / t h e Enter
shown count '/the  \[2/3\]'
keys count n
shown count '/the  \[3/3\]'
keys count n
shown count '/the  \[1/3\]'
keys count N
shown count '?the  \[3/3\]'
keys count l
shown count 'three  3:2  r'
counted="$("${TMUX[@]}" capture-pane -p -t count | tail -n 1)"
[[ "$counted" != *'['*/*']'* ]] || fail "the row outlived the key: $counted"
keys count : q Enter
ended count
[[ "$ENDED" == 0 ]] || fail "the count pane did not quit"

# --- start to first frame -------------------------------------------
mkdir "$DIR/start-dir"
touch "$DIR/start-dir/first-entry"
timed_start() {
    local name="$1" file="$2" config="$3" before after millis
    before="$EPOCHREALTIME"
    start "$name" "$DIR" "XDG_CONFIG_HOME='$config' $BIN $file"
    if [[ "$file" == start-dir ]]; then
        shown "$name" '^first-entry'
    else
        editing "$name" "$file"
    fi
    after="$EPOCHREALTIME"
    keys "$name" : qa ! Enter
    ended "$name"
    [[ "$ENDED" == 0 ]] || fail "the $name editor did not quit"
    millis="$(printf '%s %s\n' "$after" "$before" \
        | awk '{ printf "%d", ($1 - $2) * 1000 }')"
    printf 'smoke.sh: %s start to first frame %s ms (tmux included)\n' \
        "$name" "$millis"
    if [[ "$BIN" == */release/* && "$millis" -ge 50 ]]; then
        fail "$name first frame took $millis ms"
    fi
}
timed_start time other "$DIR/config"
timed_start time-dir start-dir "$DIR/config"
timed_start time-init other "$DIR/rc-default-home/.config"
timed_start time-dir-init start-dir "$DIR/rc-default-home/.config"
echo "smoke.sh: the editor role holds"
