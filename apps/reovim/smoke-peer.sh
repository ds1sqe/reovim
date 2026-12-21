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
    keys "$peer" "$command" Enter
    shown "$peer" 'writing' bottom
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
