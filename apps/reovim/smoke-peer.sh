# Hold the peer's next send after it has drawn its first writing frame.
# Only the peer can seal this copy. The host can still serve its own
# terminal, but will get no reply if it asks the peer about the write.
cat > "$DIR/hold-copy.py" <<'PY'
import select
import socket
import sys
from pathlib import Path

listen, server = sys.argv[1:]
with socket.socket(socket.AF_UNIX) as listener:
    listener.bind(listen)
    listener.listen(1)
    print("ready", flush=True)
    peer, _ = listener.accept()

with peer, socket.socket(socket.AF_UNIX) as host:
    host.connect(server)
    while True:
        readable, _, _ = select.select([host, peer], [], [])
        for sender in readable:
            data = sender.recv(65536)
            if not data:
                raise SystemExit("connection ended before the copy")
            if sender is host:
                peer.sendall(data)
            elif any(p.stat().st_size >= 1 << 20
                     for p in Path().glob("copy.*~")):
                print("held", flush=True)
                while host.recv(65536):
                    pass
                sys.exit(0)
            else:
                host.sendall(data)
PY

peer_write() {
    local role=$1 host="host-$1" peer="peer-$1" work until
    local socket="$DIR/run/$1.sock" log="$DIR/$1.log"
    local link=$socket file=host command=:w quit=:qa
    mkdir -p "$ROOT/tmp"
    work=$(mktemp -d "$ROOT/tmp/peer-write.XXXXXXXX")
    truncate -s 65M "$work/big"
    if [[ $role == edited ]]; then
        file=big
        link="$DIR/run/peer.sock"
        command=":w! $work/copy"
        quit=':qa!'
        truncate -s 65M "$work/copy"
    else
        # An unrelated clean file lets the host take an ordinary quit.
        printf 'host\n' > "$work/host"
        printf '\240' > "$work/expected"
    fi
    truncate -s 65M "$work/expected"
    start "$host" "$work" "$BIN --socket $socket --log $log $file"
    editing "$host" "$file"
    if [[ $role == edited ]]; then
        keys "$host" ':mount hex' Enter
        shown "$host" '00000000: 0000'
        keys "$host" 10lrA
        shown "$host" '00000000: a000'
        start hold-copy "$work" "python3 -I $DIR/hold-copy.py $link $socket"
        shown hold-copy '^ready$'
    fi
    start "$peer" "$work" "$BIN tui --socket $link $work/big"
    editing "$peer" big
    keys "$peer" ':mount hex' Enter
    if [[ $role == clean ]]; then
        shown "$peer" '00000000: 0000'
        keys "$peer" 10lrA
    fi
    shown "$peer" '00000000: a000'
    # The row can be gone again before a look at it.
    "${TMUX[@]}" pipe-pane -t "$peer" "cat > '$DIR/$peer.raw'"
    keys "$peer" "$command" Enter
    on_disk grep -qas writing "$DIR/$peer.raw" || unseen "$peer" writing
    if [[ $role == edited ]]; then
        shown hold-copy '^held$'
        printf '\240' | cmp -n 1 - "$work"/copy.*~ ||
            fail "$peer did not stage the shared edit"
    fi
    keys "$host" "$quit" Enter
    until=$((SECONDS + 120))
    while [[ ! -s "$DIR/exit-$host" && $SECONDS -lt $until ]]; do
        sleep 0.1
    done
    ended "$host"
    [[ $ENDED == 0 ]] || fail "$host failed to quit"
    if [[ $role == edited ]]; then
        ended hold-copy
        [[ $ENDED == 0 ]] || fail "the held peer did not see the host leave"
        cmp "$work/expected" "$work/copy" || fail "$host changed the copy"
    fi
    cmp "$work/expected" "$work/big" || fail "$host left wrong source bytes"
    ! compgen -G "$work/*.*~" || fail "$peer left a temporary file"
    [[ -s $log ]] || fail "missing log for $host"
    ! grep -q 'may remain on the server' "$log" ||
        fail "$host warned about a server that ended"
    ended "$peer"
    rm -r -- "$work"
}
peer_write edited
peer_write clean

# An attached editor takes names from where it was started, not from the
# server's directory; a server that does not see a name says so.
mkdir -p "$DIR/names"/{server,mine}
printf 'the server file\n' > "$DIR/names/server/a.txt"
printf 'my own file\n' > "$DIR/names/mine/a.txt"
printf 'my other file\n' > "$DIR/names/mine/b.txt"
printf 'mine alone\n' > "$DIR/names/mine/c.txt"
names_server() {
    start "names-$1" "$DIR/names/server" \
        "$BIN server --root $2 --socket $DIR/names/$1.sock"
    shown "names-$1" 'reovim server:'
}
names_server wide /
start names "$DIR/names/mine" "$BIN tui --socket $DIR/names/wide.sock a.txt"
shown names '^my own file'
keys names ':e b.txt' Enter
shown names '^my other file'
keys names ggA ' saved' Escape ':wq' Enter
ended_saving names
[[ "$ENDED" == 0 && "$(cat "$DIR/names/mine/b.txt")" == *saved ]] ||
    fail 'an attached editor did not save the file beside it'
names_server narrow "$DIR/names/server"
start names-own "$DIR/names/mine" \
    "$BIN tui --socket $DIR/names/narrow.sock a.txt"
shown names-own '^the server file'
shown names-own "is the server's own" bottom
keys names-own ':q' Enter
start names-none "$DIR/names/mine" \
    "$BIN tui --socket $DIR/names/narrow.sock c.txt"
shown names-none 'c.txt: the server does not see'
ended names-none
[[ "$ENDED" == 1 ]] || fail 'a name the server does not see was opened'
[[ ! -e "$DIR/names/server/c.txt" ]] || fail 'a new file was made for it'

# The server's root is the directory a link leads to, and `..` after a
# linked directory is above that one, as the shell has it.
mkdir -p "$DIR/names/far/deep"
printf 'the far file\n' > "$DIR/names/far/a.txt"
ln -s ../far/deep "$DIR/names/mine/lo"
ln -s mine "$DIR/names/link"
names_server linked "$DIR/names/link"
start names-new "$DIR/names/mine" \
    "$BIN tui --socket $DIR/names/linked.sock new.txt"
shown names-new 'new.txt'
keys names-new inew Escape ':wq' Enter
ended_saving names-new
[[ "$ENDED" == 0 && "$(cat "$DIR/names/mine/new.txt")" == new ]] ||
    fail 'a server over a link did not see its own directory'
climbs() {
    start "climb-$1" "$DIR/names/mine" "$2 lo/../a.txt"
    shown "climb-$1" '^the far file'
    keys "climb-$1" ggA " $1" Escape ':wq' Enter
    ended_saving "climb-$1"
    [[ "$ENDED" == 0 && "$(cat "$DIR/names/far/a.txt")" == *"$1" ]] ||
        fail "$1: a climb from a link saved another file"
    sed -i 's/ .*/ far file/' "$DIR/names/far/a.txt"
}
climbs attached "$BIN tui --socket $DIR/names/wide.sock"
climbs bare "$BIN"
# A root that climbs is the same directory, not the one beside the link.
names_server climbed "$DIR/names/mine/lo/.."
# The path may be too long for one row, so the words are read from a file.
start names-beside "$DIR/names/mine" \
    "($BIN tui --socket $DIR/names/climbed.sock $DIR/names/mine/a.txt \
    2> $DIR/names/beside; code=\$?; echo left; exit \$code)"
shown names-beside '^left'
ended names-beside
[[ "$ENDED" == 1 ]] || fail 'a file beside the climbed root was opened'
grep -q 'a.txt: the server does not see' "$DIR/names/beside" ||
    fail 'nothing said that the server does not see the file'
climbs climbed "$BIN tui --socket $DIR/names/climbed.sock"
# No directory before the `..`: nothing is opened.
ln -s nowhere "$DIR/names/mine/broken"
for name in nodir broken; do
    start "none-$name" "$DIR/names/mine" \
        "$BIN $name/../a.txt; $BIN tui --socket $DIR/names/wide.sock \
        $name/../b.txt"
    shown "none-$name" "no directory before .*$name/../a.txt"
    shown "none-$name" "no directory before .*$name/../b.txt"
    ended "none-$name"
    [[ "$ENDED" == 1 ]] || fail "a name through $name was opened"
done
# And inside the editor.
climbs_inside() {
    start "inside-$1" "$DIR/names/mine" "$2 b.txt"
    shown "inside-$1" '^my other file'
    keys "inside-$1" ':e lo/../a.txt' Enter
    shown "inside-$1" '^the far file\|far file'
    keys "inside-$1" ggA " inside-$1" Escape ':w' Enter
    shown "inside-$1" written bottom
    keys "inside-$1" ':e! nodir/../a.txt' Enter
    shown "inside-$1" 'E345: .*no directory before' bottom
    keys "inside-$1" ':w! nodir/../a.txt' Enter
    shown "inside-$1" 'E212: .*no directory before' bottom
    keys "inside-$1" ':q' Enter
    ended "inside-$1"
    [[ "$ENDED" == 0 &&
        "$(cat "$DIR/names/far/a.txt")" == *"inside-$1" ]] ||
        fail "$1: a climb inside the editor saved another file"
}
climbs_inside attached "$BIN tui --socket $DIR/names/wide.sock"
climbs_inside bare "$BIN"
[[ "$(cat "$DIR/names/mine/a.txt")" == 'my own file' ]] ||
    fail 'a climb from a link changed the file beside the person'

# A deleted working directory takes only the names that start there.
gone() {
    local dir="$DIR/names/gone"
    mkdir "$dir"
    # The second editor covers the words of the first at once, so they are
    # read from a file.
    start "gone-$1" "$dir" "rmdir $dir; $2 b.txt 2> $dir-$1; \
        $2 $DIR/names/mine/b.txt"
    shown "gone-$1" '^my other file'
    grep -q 'b.txt: the working directory is gone' "$dir-$1" ||
        fail "$1: nothing said that the working directory is gone"
    shown "gone-$1" 'The working directory is gone' bottom
    keys "gone-$1" ':q' Enter
    ended "gone-$1"
    [[ "$ENDED" == 0 ]] || fail "$1: no editor without a working directory"
}
gone attached "$BIN tui --socket $DIR/names/wide.sock"
gone bare "$BIN"
for name in wide narrow linked climbed; do
    "${TMUX[@]}" kill-session -t "names-$name"
done

# A Hex view left while its save goes on. The file has two names, so the
# save writes over it in place, and has to wait for this lease.
cat > "$DIR/lease.py" <<'PY'
import fcntl
import signal
import sys

signal.signal(signal.SIGIO, lambda *_: print("asked", flush=True))
with open(sys.argv[1], "r+") as file:
    fcntl.fcntl(file, fcntl.F_SETLEASE, fcntl.F_WRLCK)
    print("held", flush=True)
    sys.stdin.readline()
PY
mkdir "$DIR/leaves"
printf 'text\n' > "$DIR/leaves/text"
printf 'bytes\n' > "$DIR/leaves/bytes"
ln "$DIR/leaves/bytes" "$DIR/leaves/again"
start leaves "$DIR/leaves" "$BIN text"
editing leaves text
keys leaves ':e bytes' Enter
shown leaves '^bytes'
keys leaves ':mount hex' Enter
shown leaves '00000000: 6279'
keys leaves 10lr4
shown leaves '00000000: 4279'
start lease "$DIR/leaves" "python3 -I $DIR/lease.py bytes"
shown lease '^held$'
keys leaves ':w' Enter
shown lease '^asked$'
keys leaves C-c
shown leaves 'Stopped waiting, still saving "bytes"' bottom
keys leaves ':b0' Enter
shown leaves '^text'
shown leaves 'Stopped waiting, still saving "bytes"' bottom
keys lease Enter
saved leaves
[[ "$(cat "$DIR/leaves/again")" == Bytes ]] ||
    fail "the view that was left lost its save"
keys leaves ':q' Enter
ended leaves
[[ "$ENDED" == 0 ]] || fail "a saved view kept the editor: $ENDED"
