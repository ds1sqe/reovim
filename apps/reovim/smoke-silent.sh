# A Server that does not answer, that answers again, and that ends.
silent='The server does not answer. Ctrl-C twice leaves.'
printf 'one\ntwo\n' > "$DIR/refusals/silent"
silently() {
    start "$1" "$DIR" "$BIN tui --socket '$socket' silent; code=\$?; \
        stty -a > '$DIR/stty-$1'; (exit \$code)"
}
# Two Ctrl-C, and the terminal is as it was.
left() {
    shown "$1" "$silent" bottom
    keys "$1" C-c C-c
    ended "$1"
    [[ "$ENDED" == 1 ]] || fail "leaving a silent Server exited $ENDED"
    grep -q ' icanon' "$DIR/stty-$1" || fail "tty left raw by $1"
    shown "$1" 'left during a wait for an answer'
    kill -CONT "$SERVER_PID"
}

# Every key typed during the wait runs once, in order, and one Ctrl-C
# does not leave.
silently waits
shown waits '^one$'
kill -STOP "$SERVER_PID"
shown waits "$silent" bottom
keys waits A - a Escape C-c x A b Escape
shown waits "$silent" bottom
kill -CONT "$SERVER_PID"
shown waits '^one-b$'
# Each change is sent by itself: the last one has gone too.
shown waits 'silent  1:5  r[0-9]*\[+\] All' bottom

# Idle on a changed draft. The finished change stays in the Server.
kill -STOP "$SERVER_PID"
left waits
silently draft
shown draft '^one-b$'
# In the buffer line: the row can hold a notice for some seconds.
shown draft '^\*silent'

# With a save just asked for. It may have reached the Server or not.
keys draft ':w' Enter
kill -STOP "$SERVER_PID"
left draft
[[ "$(cat "$DIR/refusals/silent")" == one?(-b)$'\ntwo' ]] ||
    fail "a save in a silent wait left half a file"

# A line of the cli that follows takes its Ctrl-C too.
watchers() { "$BIN" cli --socket "$socket" cat /sys/info/watchers; }
before="$(watchers)"
start follows "$DIR" "$BIN cli --socket '$socket' watch /sys/log"
for ((i = 0; i < 400 && $(watchers) <= before; i++)); do sleep 0.01; done
(($(watchers) > before)) || fail "nobody watches the Server"
kill -STOP "$SERVER_PID"
pkill -INT -f "^$BIN cli --socket $socket watch /sys/log\$"
ended follows
[[ "$ENDED" == 1 ]] || fail "the silent watch exited $ENDED"
shown follows 'left during a wait for an answer'
kill -CONT "$SERVER_PID"

# The Server answers, but the editor that has the answer does not. The
# last two Sessions are that editor's and the one of this cli.
silently owes
shown owes '^one-b$'
other="$("$BIN" cli --socket "$socket" ls /session | sort -n | tail -n 2)"
other="/session/${other%%$'\n'*}/client"
other+="/$("$BIN" cli --socket "$socket" ls "$other")"
silently asks
shown asks '^one-b$'
owing="$(pgrep -o -f "^$BIN tui --socket $socket silent\$")"
SUSPENDED_PID="$owing"
kill -STOP "$owing"
keys asks ":cat $other/self/vim/mode" Enter
shown asks 'Waiting for another editor. Ctrl-C twice leaves.' bottom
keys asks A + c Escape
kill -CONT "$owing"
shown asks '^one-b+c$'
# On a busy machine the first question can have ended by its limit of two
# seconds. Until that editor answers, the next is refused at once.
on_disk "$BIN" cli --socket "$socket" cat "$other/self/vim/mode" \
    > /dev/null 2>&1 || fail "the editor let go on gave no answer"
kill -STOP "$owing"
keys asks ":cat $other/self/vim/mode" Enter
shown asks 'Waiting for another editor. Ctrl-C twice leaves.' bottom
keys asks C-c C-c
ended asks
[[ "$ENDED" == 1 ]] || fail "leaving a wait for an editor exited $ENDED"
shown asks 'left during a wait for an answer'
kill -CONT "$owing"
unset SUSPENDED_PID
keys owes ':qa!' Enter
ended owes

start severed "$DIR" "$BIN tui --socket '$socket' note"
shown severed '^unsaved-kept'
kill -KILL "$SERVER_PID"
wait "$SERVER_PID" 2>/dev/null || true
unset SERVER_PID
ended severed
[[ "$ENDED" == 1 ]] || fail "server loss exited $ENDED"
shown severed 'link gone, changes that were not saved are lost'
