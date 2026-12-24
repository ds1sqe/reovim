#!/usr/bin/env bash
# Sourced by smoke.sh with its private tmux server.
# A paste is text in every mode, and the terminal is told to mark none
# once the editor stops or ends.
mkdir "$DIR/pasted"
printf 'if (a) {\n    b("x");\n}\n' > "$DIR/pasted/code"
printf 'one\033:q!\ntwo\003' > "$DIR/pasted/control"

# `text` as the terminal sends it: marked, when the pane asked for it.
paste_in() {
    "${TMUX[@]}" load-buffer -b pasted "$2"
    "${TMUX[@]}" paste-buffer -p -b pasted -t "$1"
}

# What the pane was last told about marks is `h`, on, or `l`, off.
marks() {
    local i last=
    for ((i = 0; i < 2000; i++)); do
        last="$(grep -ao '?2004[hl]' "$DIR/pasted/$1.raw" | tail -n 1)" || true
        [[ "$last" != "?2004$2" ]] || return 0
        sleep 0.005
    done
    fail "$1: the terminal has ${last:-nothing}, not ?2004$2: $3"
}

pasting() {
    printf '    abc\n' > "$DIR/pasted/$1.txt"
    # The pane waits until its output is recorded.
    start "$1" "$DIR/pasted" "read -r; $BIN $1.txt"
    "${TMUX[@]}" pipe-pane -t "$1" "cat > '$DIR/pasted/$1.raw'"
    keys "$1" Enter
    editing "$1" "$1.txt"
    marks "$1" h 'the start'
}

pasting insert
keys insert A Enter
paste_in insert "$DIR/pasted/code"
shown insert '^}$'
keys insert Escape ':w' Enter
saved insert
holds "$DIR/pasted/insert.txt" $'    abc\n    if (a) {\n    b("x");\n}'
keys insert Escape ':q' Enter
ended insert
marks insert l 'the end'

# Pasted control bytes are no keys: nothing of it quits.
pasting normal
keys normal G '$'
paste_in normal "$DIR/pasted/control"
shown normal 'two'
keys normal u
shown normal '^    abc$'
# `a`, a byte that is no text, `b`.
"${TMUX[@]}" send-keys -t normal -H 1b 5b 32 30 30 7e 61 ff 62 \
    1b 5b 32 30 31 7e
shown normal 'E: the paste is not UTF-8' bottom
shown normal '^    abc$'
keys normal ':'
paste_in normal "$DIR/pasted/code"
shown normal ':if (a) {' bottom
keys normal Escape
# No end comes: Ctrl-C after a pause gives it up, and after one more a key
# is a key. A person who types on is told why nothing happens.
"${TMUX[@]}" send-keys -t normal -H 1b 5b 32 30 30 7e 61
sleep 0.7
keys normal C-c
shown normal 'paste given up: keys are dropped until a pause' bottom
sleep 0.7
keys normal I Z Escape
shown normal 'Zabc'
keys normal u

editor="$("${TMUX[@]}" display -p -t normal '#{pane_pid}')"
editor="$(ps -o pid= --ppid "$editor" | tr -d ' ')"
SUSPENDED_PID="$editor"
kill -TSTP "$editor"
marks normal l 'a stop'
for ((i = 0; i < 400; i++)); do
    [[ "$(ps -o stat= -p "$editor")" == T* ]] && break
    sleep 0.005
done
kill -CONT "$editor"
SUSPENDED_PID=""
marks normal h 'going on'
kill -TERM "$editor"
ended normal
marks normal l 'a signal'
