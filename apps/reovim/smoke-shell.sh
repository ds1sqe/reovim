# A shell beside three editors on one server: the first quits, the link
# of the second drops, the third is stopped and goes on.
mkdir "$DIR/aside"
printf 'shared\n' > "$DIR/aside/file"
shell="$DIR/run/shell.sock"
"$BIN" server --root "$DIR/aside" --socket "$shell" > "$DIR/aside.log" 2>&1 &
SERVER_PID=$!
for ((i = 0; i < 200; i++)); do
    [[ -S "$shell" ]] && break
    sleep 0.01
done
printf '<3>before them' > "$DIR/aside/line"
"$BIN" cli --socket "$shell" cat /module/fs/root/line '|' \
    put /sys/log > /dev/null
declare -A home=()
for name in quits drops stops; do
    sized "$name" "$DIR" 100 24 "$BIN tui --socket '$shell' file"
    shown "$name" '^shared'
done
# Each has a Session of its own, in the order they came: the shell that
# wrote the line, then the editors.
for number in 2 3 4; do
    name=$(sed -n "${number}p" <<< $'shell\nquits\ndrops\nstops')
    home[$name]="/session/$number/client/$number"
    [[ "$("$BIN" cli --socket "$shell" cat "${home[$name]}/role")" == tui ]] \
        || fail "$name is no tui"
done
# The editor under the pane's own bash.
editor_of() {
    local pane
    pane=$("${TMUX[@]}" display-message -p -t "$1" '#{pane_pid}')
    ps -o pid= --ppid "$pane" | tr -d ' ' | head -n 1
}
refused() {
    local target="$1" want="$2" said
    if said=$("$BIN" cli --socket "$shell" cat "$target" 2>&1); then
        fail "$target was read: $said"
    fi
    [[ "$said" == *"$want" ]] || fail "$target said $said"
}
history=self/notifications/history
keys quits : q Enter
ended quits
[[ "$ENDED" == 0 ]] || fail "the first editor exited $ENDED"
for ((i = 0; i < 200; i++)); do
    listed=$("$BIN" cli --socket "$shell" ls /session)
    grep -qx 2 <<< "$listed" || break
    sleep 0.01
done
! grep -qx 2 <<< "$listed" || fail "an editor that quit is listed: $listed"
kill -KILL "$(editor_of drops)"
ended drops
for ((i = 0; i < 200; i++)); do
    listed=$("$BIN" cli --socket "$shell" ls "${home[drops]}")
    grep -qx self <<< "$listed" || break
    sleep 0.01
done
grep -qx heard <<< "$listed" || fail "a dropped link is not listed: $listed"
refused "${home[drops]}/$history" 'the link of client 3 is down'
SUSPENDED_PID=$(editor_of stops)
kill -STOP "$SUSPENDED_PID"
started=$SECONDS
refused "${home[stops]}/$history" 'Busy: client 4 gave no answer in 2 s'
((SECONDS - started <= 5)) || fail 'a stopped editor held the shell'
kill -CONT "$SUSPENDED_PID"
unset SUSPENDED_PID
keys stops ggx
shown stops '^hared'
said=$("$BIN" cli --socket "$shell" cat "${home[stops]}/$history") \
    || fail 'an editor that goes on is not read'
[[ "$said" != *'before them'* ]] || fail "an old line is news: $said"
# Its windows and its side listing, each cell under one name.
keys stops ':vsplit' Enter
keys stops Space e
shown stops '^\.\./'
shown stops '^root  *1:1' bottom
inside="${home[stops]}/self"
"$BIN" cli --socket "$shell" ls "$inside/vim/windows" > "$DIR/windows.txt"
[[ $(wc -l < "$DIR/windows.txt") == 3 ]] || fail 'three windows are not listed'
while read -r number; do
    for cell in size:window_size view:window_view current:window_view; do
        "$BIN" cli --socket "$shell" stat \
            "$inside/dev/windows/$number/${cell%:*}" < /dev/null \
            | grep -q "${cell#*:}" || fail "$number/$cell has no type"
    done
done < "$DIR/windows.txt"
[[ "$("$BIN" cli --socket "$shell" cat "$inside/directories/0")" \
    == '../'* ]] || fail 'the listing is not read by its name'
[[ "$("$BIN" cli --socket "$shell" cat "$inside/vim/point")" \
    == '/self/directories/0:'* ]] || fail 'the point does not name the listing'
keys stops C-w l
"$BIN" cli --socket "$shell" ls "${home[stops]}/self/dev" > "$DIR/dev.txt"
for name in display input windows; do
    grep -qx "$name" "$DIR/dev.txt" || fail "$name is not listed under dev"
done
# The plain forms, each typed as a person types it: words, and an end.
asks() { timeout 20 "$BIN" cli --socket "$shell" "$@" 2>&1; }
says() {
    local want="$1" said
    shift
    said=$(asks "$@") || [[ $? != 124 ]] || fail "$* does not end"
    [[ "$said" == *"$want"* ]] || fail "$* said ${said:0:400}"
}
says ' containers, ' tree /
says '── session' tree / 1
says '── display' tree "$inside/dev" 1
says 'keys <target> <notation>' help keys
says 'tree [target] [L]' help tree
says 'no command is named "nosuch"' help nosuch
says '{cols=' cat "$inside/dev/windows/0/size"
says 'cursor=' cat "$inside/dev/windows/0/current"
says 'is a service (directory)' cat "$inside/directories/list"
asks dmesg > /dev/null || fail 'dmesg does not end'
asks -c 'use client.keymap' || fail 'an api that is served is not usable'
says '/sys/nosuch is missing' ls /sys/nosuch
[[ $(asks ls "$inside/vim/bin" | grep -cx 'write\|bnext') == 2 ]] \
    || fail 'the commands of Vim are not listed'
# Every name below a target, listed and read; none may answer `Invalid`.
walked() {
    local socket="$1" top="$2"
    # A job of the Git Module can end between its listing and its reading,
    # and is Invalid then. What stays Invalid is a fault.
    for _ in 1 2 3; do
        timeout 60 "$BIN" cli --socket "$socket" tree "$top" 9 \
            > "$DIR/tree.txt" || fail "tree $top 9 on $socket exited $?"
        grep -q Invalid "$DIR/tree.txt" || break
    done
    awk -F '── ' -v top="${top%/}" 'NF > 1 {
        gsub(/│/, " ", $1); gsub(/├|└/, "", $1)
        depth = length($1) / 4
        at[depth] = $2
        path = top
        for (i = 0; i <= depth; i++) path = path "/" at[i]
        printf "ls \"%s\"\ncat \"%s\"\n", path, path
    }' "$DIR/tree.txt" > "$DIR/lines.txt"
    [[ $(wc -l < "$DIR/lines.txt") -gt 200 ]] || fail "$top is short"
    timeout 240 "$BIN" cli --socket "$socket" < "$DIR/lines.txt" \
        2> "$DIR/walk.err" > /dev/null || [[ $? != 124 ]] \
        || fail "the walk of $top does not end"
    sed -i '\|/module/git/[0-9]|d' "$DIR/walk.err"
    ! grep -q Invalid "$DIR/tree.txt" "$DIR/walk.err" \
        || fail "$(grep -h Invalid "$DIR/tree.txt" "$DIR/walk.err" | head -n 3)"
}
walked "$shell" /
sized bare "$DIR/aside" 100 24 "$BIN --socket $DIR/bare.sock file"
editing bare file
# Not all of it: the files it serves are those of the whole disk.
walked "$DIR/bare.sock" /session/1
walked "$DIR/bare.sock" /sys
keys bare : q Enter
ended bare
# A person at another shell opens a split and reads it back.
asks keys "$inside/dev/input/keyboard" ':vsplit<CR>'
[[ $(asks ls "$inside/dev/windows" | wc -l) -ge 4 ]] || fail 'no new window'
says hared capture "$inside/dev/display/0/text"
# Keys go on arriving while a shell walks the tree over and over.
(while asks tree / > "$DIR/walk.txt"; do :; done) &
WALK_PID=$!
typed=$(printf 'walk%.0s ' {1..12})
keys stops O
for word in $typed; do keys stops "$word" Space; done
keys stops Escape
shown stops "${typed% }"
kill "$WALK_PID"
wait "$WALK_PID" 2>/dev/null || true
unset WALK_PID
keys stops : 'qa!' Enter
ended stops
[[ $(cat "$DIR/aside/file") == shared ]] || fail 'the shell changed the file'
kill -KILL "$SERVER_PID"
wait "$SERVER_PID" 2>/dev/null || true
unset SERVER_PID
rm -r "$shell" "$DIR/aside"
