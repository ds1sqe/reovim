#!/usr/bin/env bash
# Sourced by smoke.sh with its private tmux server.
# The keys behind a save that is refused were typed for what is not there.
# None of them changes the text or leaves, until an Esc.
mkdir "$DIR/refused"
echo text > "$DIR/refused/file"
start refused "$DIR/refused" "$BIN file"
editing refused file
keys refused i y Escape
shown refused '^ *ytext'
rm "$DIR/refused/file"
mkdir "$DIR/refused/file"
"${TMUX[@]}" send-keys -t refused ':w' Enter dd ':qa!' Enter
shown refused 'dropped until Esc; not written: "file"' bottom
keys refused ':q!' Enter dd
seen refused '^ *ytext' || fail "a key ran behind a refused save"
[[ ! -e "$DIR/exit-refused" ]] || fail "the editor left behind a refused save"
keys refused Escape ':q!' Enter
ended refused
[[ "$ENDED" == 0 ]] || fail "leaving after the refused save exited $ENDED"
