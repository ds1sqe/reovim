# Sourced by smoke.sh: the first frame is there within 50 ms, the start of
# the pane included.
mkdir "$DIR/start-dir"
touch "$DIR/start-dir/first-entry"
# What a start took by the clock, into `TOOK`. tmux hands over what the
# pane gets as it comes, for a look at the pane costs more than a frame.
one_start() {
    local name="$1" command="$2" text="$3" before after client line got=
    before="${EPOCHREALTIME/./}"
    coproc PANE { exec "${TMUX[@]}" -C new-session -s "$name" -x 80 -y 24 \
        -c "$DIR" bash -c "$command; echo \$? > '$DIR/exit-$name'; sleep 30"; }
    client="$PANE_PID"
    while [[ "$got" != *"$text"* ]]; do
        read -r -t "$DISK_SECONDS" line <&"${PANE[0]}" \
            || fail "$name never showed $text"
        got+="${line#%output * }"
    done
    after="${EPOCHREALTIME/./}"
    TOOK=$(((after - before + 999) / 1000))
    "${TMUX[@]}" detach-client -s "$name"
    wait "$client" || true
}
# End the session of a start and wait for its shell to be gone: what is
# left behind slows the starts after it.
cleared() {
    local shell
    shell="$("${TMUX[@]}" display-message -p -t "$1" '#{pane_pid}')"
    "${TMUX[@]}" kill-session -t "$1"
    on_disk test ! -e "/proc/$shell" || fail "$1 left its shell behind"
}
# A busy machine makes some starts late, a slow editor makes all of them
# late: the best of a few is held to the limit, and the first one within
# it ends the step. With more work than processors no start may be in
# time, so there a miss tells nothing of the editor and is only printed.
timed_start() {
    local label="$1" file="$2" config="$3" text="$4"
    local name best=100000 n=0 TOOK load cpus
    while ((best > 50 && n < 20)); do
        n=$((n + 1))
        name="$label-$n"
        one_start "$name" "XDG_CONFIG_HOME='$config' $BIN $file" "$text"
        ((TOOK >= best)) || best="$TOOK"
        keys "$name" : qa ! Enter
        ended "$name"
        [[ "$ENDED" == 0 ]] || fail "the $name editor did not quit"
        cleared "$name"
        [[ "$BIN" == */release/* ]] || break
    done
    printf 'smoke.sh: %s start to first frame %s ms, start %s (%s)\n' \
        "$label" "$best" "$n" 'tmux included'
    [[ "$BIN" == */release/* ]] && ((best > 50)) || return 0
    read -r load _ < /proc/loadavg
    cpus="$(nproc)"
    ((10#${load/./} > cpus * 100)) \
        || fail "$label first frame took $best ms, the best of $n starts"
    printf 'smoke.sh: %s first frame not judged: ' "$label"
    printf 'best %s ms at load %s on %s processors\n' "$best" "$load" "$cpus"
}
# The tmux server ends with its last pane; one stays for the whole step.
"${TMUX[@]}" new-session -d -s starts sleep 1000
timed_start time other "$DIR/config" 'other  1:1  r'
timed_start time-dir start-dir "$DIR/config" 'first-entry'
timed_start time-init other "$DIR/rc-default-home/.config" 'other  1:1  r'
timed_start time-dir-init start-dir "$DIR/rc-default-home/.config" \
    'first-entry'
