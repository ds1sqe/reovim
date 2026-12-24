# The point, and <Leader>y that shares it.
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
keys point G
landed point 'README.md  20:1  r'

# The default point-copy binding retains an explicit clipboard job.
tool=no
for name in wl-copy xclip xsel pbcopy; do
    command -v "$name" > /dev/null 2>&1 && tool=yes
done
if [[ "$tool" == yes ]]; then
    keys point 1 2 G '\' y
    clipboard_equals "$pself/dev/clipboard" "$DIR/point/README.md:12"
    # A tool that needs its time, as on a busy machine, is not cut off.
    touch "$XDG_RUNTIME_DIR/slow-copy"
    keys point V 2 j '\' y
    clipboard_equals "$pself/dev/clipboard" "$DIR/point/README.md:12-14"
    rm "$XDG_RUNTIME_DIR/slow-copy"
else
    printf 'smoke.sh: no clipboard tool on PATH; <Leader>y not checked\n'
fi
# The host in front, by keys, and back in a shell.
host="$(uname -n)"
keys point 1 2 G '\' t r h
shown point 'pointhost: on' bottom
if [[ "$tool" == yes ]]; then
    keys point '\' y
    clipboard_equals "$pself/dev/clipboard" "$host:$DIR/point/README.md:12"
fi
start hosted "$DIR" "$BIN $host:$DIR/point/README.md:12"
shown hosted 'README.md  12:'
keys hosted : q Enter
ended hosted
if refused="$("$BIN" "no.such.host:~/a:3" 2>&1)"; then
    fail 'a file on another host was opened'
fi
[[ "$refused" == *'is on the host no.such.host'* ]] || fail "$refused"
keys point : q Enter
ended point
[[ "$ENDED" == 0 ]] || fail "the point pane did not quit"
