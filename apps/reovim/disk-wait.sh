# Sourced by smoke.sh and parity.sh: the one limit of a wait on the disk
# or on another program. Either can take many seconds on a busy machine,
# so this tells what never ends from what is late, and measures nothing.
# apps/reovim/tests/waits.rs sets it short to see such a save fail.
readonly DISK_SECONDS="${REOVIM_DISK_SECONDS:-60}"

# Where a run makes its directory. Short by itself, for smoke reads paths
# off a pane of 80 columns; waits.rs gives a place it removes.
readonly RUNS="${REOVIM_RUNS:-/tmp}"

# What a quit that saves nothing has: nothing slow is left to do then,
# so one that takes longer is a fault of the editor's own.
readonly QUIT_SECONDS=5

# End the script's own tmux server. tmux leaves its socket file behind.
tmux_gone() {
    local socket
    socket="$("${TMUX[@]}" display-message -p '#{socket_path}' 2>/dev/null)" \
        || return 0
    "${TMUX[@]}" kill-server 2>/dev/null || true
    rm -f -- "$socket"
}

# Wait until the command given succeeds, as long as the disk may take.
on_disk() {
    within "$DISK_SECONDS" "$@"
}

# Wait `limit` seconds at most until the command after it succeeds.
within() {
    local end=$((SECONDS + $1))
    shift
    until "$@"; do
        ((SECONDS <= end)) || return 1
        sleep 0.005
    done
}

# Wait for a pattern on smoke's pane, as `seen` takes it, that a save
# has to end first.
landed() {
    on_disk seen "$@" || unseen "$@"
}

# Wait for smoke's pane to say its file is on the disk.
saved() {
    landed "$1" written bottom
}

# The exit code of the pane `name`, once it has ended, into `ENDED`. A
# `fail` in a `$(ended ...)` would leave its caller an empty code, so it
# goes back in a variable. The quit saves nothing.
ENDED=
ended() {
    exited "$1" "$QUIT_SECONDS"
}

# As `ended`, of a pane whose quit saves, or waits for a save before it.
ended_saving() {
    exited "$1" "$DISK_SECONDS"
}

# Whether the editor still runs in the pane `name`.
lives() {
    local tty args
    tty="$("${TMUX[@]}" display-message -p -t "$1" '#{pane_tty}')"
    args="$(ps -t "${tty#/dev/}" -o args= || true)"
    grep -q "^$BIN\( \|\$\)" <<< "$args"
}

# The limit is the editor's. Once it has gone, its code is the shell's to
# write, and that wait is one on another program.
exited() {
    local name="$1" limit="$2" pids
    if within "$limit" test -s "$DIR/exit-$name" \
        || { ! lives "$name" && on_disk test -s "$DIR/exit-$name"; }; then
        ENDED="$(cat "$DIR/exit-$name")"
        return
    fi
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

# Wait for `file` to hold `want`: a save on its way to the disk, or a
# redirect's target while the run that writes it is still going.
holds() {
    on_disk contains "$@" || fail "$1 holds $(cat "$1"), not $2"
}

contains() {
    [[ "$(cat "$1")" == "$2" ]]
}
