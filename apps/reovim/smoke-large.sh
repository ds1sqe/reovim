#!/usr/bin/env bash
# Sourced by smoke.sh with its private tmux server.
# A search to the last line and a change on every line of a large file.
mkdir "$DIR/large"
{ yes 'one row of the orchard' || true; } | head -n 50000 > "$DIR/large/f"
echo 'the last word' >> "$DIR/large/f"
sed 's/o/0/g' "$DIR/large/f" > "$DIR/large/want"
start large "$DIR/large" "$BIN f"
editing large f
keys large / 'last word' Enter
shown large '^the last word'
shown large 'f  50001:5  r'
keys large : '%s/o/0/g' Enter
shown large '^the last w0rd'
keys large : wq Enter
ended_saving large
[[ "$ENDED" == 0 ]] || fail 'the large file did not quit'
cmp -s "$DIR/large/want" "$DIR/large/f" || fail 'the large file changed wrongly'
