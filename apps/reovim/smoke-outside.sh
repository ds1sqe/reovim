# Outside edits must survive a write until the user explicitly forces it.
printf 'original plan\n' > "$DIR/plan-guard.md"
sized guard "$DIR" 132 24 "$BIN plan-guard.md"
editing guard plan-guard.md
keys guard ggO 'USER LINE' Escape
shown guard '^USER LINE'
printf 'AGENT APPENDED\n' >> "$DIR/plan-guard.md"
keys guard : w Enter
shown guard 'changed since reading it!!! (add ! to override)' bottom
[[ $(cat "$DIR/plan-guard.md") == $'original plan\nAGENT APPENDED' ]] \
    || fail 'write lost the outside edit'
keys guard : 'w!' Enter
saved guard
[[ $(cat "$DIR/plan-guard.md") == $'USER LINE\noriginal plan' ]] \
    || fail 'forced write did not save the draft'
keys guard : q Enter
ended guard
[[ "$ENDED" == 0 ]] || fail 'saved plan did not quit'

# An outside edit can be recovered after a refused write.
mkdir "$DIR/reload"
plan="$DIR/reload/plan.md"
printf 'plan start\n' > "$plan"
sized reload "$DIR/reload" 132 24 "$BIN plan.md"
editing reload plan.md
printf 'first outside line\n' >> "$plan"
keys reload : checktime Enter
shown reload 'first outside line$'
shown reload '"plan.md" changed on disk, reloaded' bottom
keys reload ggA ' abandoned' Escape
shown reload 'plan start abandoned$'
printf 'second outside line\n' >> "$plan"
keys reload : w Enter
shown reload 'changed since reading it!!! (add ! to override)' bottom
keys reload : 'e!' Enter
shown reload 'second outside line$'
keys reload ggA ' kept' Escape : w Enter
saved reload
expected=$'plan start kept\nfirst outside line\nsecond outside line'
[[ $(cat "$plan") == "$expected" ]] || fail 'reloaded plan lost an edit'
rm "$plan"
keys reload : checktime Enter
shown reload '"plan.md": file gone' bottom
keys reload : w Enter
saved reload
[[ $(cat "$plan") == "$expected" ]] || fail 'removed plan not recreated'
keys reload : q Enter
ended reload
[[ "$ENDED" == 0 ]] || fail 'reloaded plan did not quit'

# A mounted view writes the same file, so it refuses in the same words.
# The large file is read on demand, so its view has a path of its own.
outside_hex() {
    local name="$1" size="$2" file="$DIR/$1.bin" theirs="$DIR/$1.theirs"
    truncate -s "$size" "$file"
    sized "$name" "$DIR" 132 24 "$BIN $name.bin"
    editing "$name" "$name.bin"
    keys "$name" ':mount hex' Enter
    shown "$name" '^00000000: 0000'
    keys "$name" 10lrA
    shown "$name" '^00000000: a000'
    truncate -s "$size" "$theirs"
    printf 'THEIRS' | dd of="$theirs" conv=notrunc status=none
    cp --sparse=always "$theirs" "$file.new"
    mv "$file.new" "$file"
    keys "$name" : w Enter
    shown "$name" 'changed since reading it!!! (add ! to override)' bottom
    shown "$name" '^00000000: a000'
    cmp "$file" "$theirs" || fail "$name wrote over the outside change"
    keys "$name" : 'e!' Enter
    shown "$name" '^00000000: 5448'
    keys "$name" : 'q!' Enter
}
outside_hex hexsmall 8000
outside_hex hexlarge 100000000

# A new mode is no change of the bytes: edits of a large file are saved.
kept="$DIR/kept.bin"
truncate -s 100000000 "$kept"
sized kept "$DIR" 132 24 "$BIN kept.bin"
editing kept kept.bin
keys kept ':mount hex' Enter
shown kept '^00000000: 0000'
keys kept 10lrA
shown kept '^00000000: a000'
chmod 600 "$kept"
keys kept : w Enter
shown kept 'written' bottom
[[ $(head -c 1 "$kept" | od -An -tx1) == ' a0' ]] \
    || fail 'the edit was not saved after chmod'
[[ $(stat -c %a "$kept") == 600 ]] || fail 'the save lost the new mode'
keys kept : q Enter
ended kept
[[ "$ENDED" == 0 ]] || fail 'the saved large file did not quit'
rm "$kept"

# Another program writes the file while the copy of a save is stored: the
# copy is whole, but not yet in place. Whether the save is refused or was
# faster than this script, what the other program wrote stays.
stored="$DIR/stored.bin"
truncate -s 100000000 "$stored"
sized stored "$DIR" 132 24 "$BIN stored.bin"
editing stored stored.bin
keys stored ':mount hex' Enter
shown stored '^00000000: 0000'
keys stored 10lrA
shown stored '^00000000: a000'
truncate -s 5000 "$DIR/stored.new"
printf 'THEIRS' | dd of="$DIR/stored.new" conv=notrunc status=none
cp "$DIR/stored.new" "$DIR/stored.theirs"
keys stored : w Enter
end=$((SECONDS + 20))
while ((SECONDS < end)); do
    copy=$(stat -c %s "$stored".*~ 2>/dev/null || true)
    [[ "$copy" == 100000000 ]] && break
    [[ $(head -c 1 "$stored" | od -An -tx1) == ' a0' ]] && break
done
mv "$DIR/stored.new" "$stored"
shown stored 'changed since reading it\|written' bottom
cmp "$stored" "$DIR/stored.theirs" || fail 'a save lost a change made during it'
keys stored : 'q!' Enter
ended stored
rm "$stored" "$DIR/stored.theirs"

# Unsaved edits of a second Client are shown before `:e!` drops them, and
# the Client that made them is told.
mkdir "$DIR/peers"
peers="$DIR/run/peers.sock"
"$BIN" server --root "$DIR/peers" --socket "$peers" > "$DIR/peers.log" 2>&1 &
SERVER_PID=$!
for ((i = 0; i < 200; i++)); do
    [[ -S "$peers" ]] && break
    sleep 0.01
done
for view in text hex; do
    printf 'yours\n' > "$DIR/peers/$view"
    for name in mine theirs; do
        sized "$name$view" "$DIR" 132 24 "$BIN tui --socket '$peers' $view"
        shown "$name$view" '^yours'
    done
    edited='^yPurs' loaded='^Fours'
    if [[ "$view" == hex ]]; then
        edited='^00000000: 7950' loaded='^00000000: 466f'
        keys "mine$view" ':mount hex' Enter
        shown "mine$view" '^00000000: 796f'
    fi
    # A copy is written from the shared text, so the edit is there then.
    keys "theirs$view" l r P : "w $view.copy" Enter
    shown "theirs$view" 'written' bottom
    printf 'Fours\n' > "$DIR/peers/new"
    mv "$DIR/peers/new" "$DIR/peers/$view"
    keys "mine$view" : 'e!' Enter
    shown "mine$view" 'unsaved edits elsewhere: :e! drops them' bottom
    shown "mine$view" "$edited"
    keys "mine$view" : 'e!' Enter
    shown "mine$view" "$loaded"
    shown "theirs$view" 'loaded again: unsaved edits dropped' bottom
    # That window still shows its edits, so nothing it does goes further.
    keys "theirs$view" u
    shown "theirs$view" 'W12: changed in another Client' bottom
    shown "theirs$view" '^yPurs'
    keys "theirs$view" : w Enter
    shown "theirs$view" 'W12: changed in another Client' bottom
    for name in mine theirs; do
        keys "$name$view" : 'q!' Enter
        ended "$name$view"
        [[ "$ENDED" == 0 ]] || fail "$name$view exited $ENDED"
    done
    [[ $(cat "$DIR/peers/$view") == Fours ]] || fail 'the file was written'
done
kill -KILL "$SERVER_PID"
wait "$SERVER_PID" 2>/dev/null || true
unset SERVER_PID
rm -r "$peers" "$DIR/peers"

# A text that is not UTF-8 takes no edit; its hex view does.
latin="$DIR/latin.txt"
printf '\xba123456\nsecond\n' > "$latin"
cp "$latin" "$DIR/latin.before"
sized latin "$DIR" 132 24 "$BIN latin.txt"
editing latin latin.txt
for typed in rY x ddp 'A!'; do
    keys latin gg0 "$typed"
    shown latin 'not UTF-8: :mount hex edits its bytes' bottom
    keys latin Escape : w Enter
    saved latin
    cmp "$latin" "$DIR/latin.before" || fail "$typed changed other bytes"
done
# The row still tells of the save before this one. Once the command row
# has taken its place, `written` is about this save.
latin_again() {
    keys latin "$1" :
    shown latin '^: *$' bottom
    keys latin w Enter
    saved latin
    holds "$latin" "$2"
}
keys latin ':mount hex' Enter
shown latin '^00000000: ba31'
latin_again 10lr4lr1 $'A123456\nsecond'
keys latin ':umount' Enter
shown latin '^A123456'
latin_again gg0rY $'Y123456\nsecond'
keys latin : q Enter
ended latin
[[ "$ENDED" == 0 ]] || fail 'the latin1 file did not quit'
# What another Client saved is there when the file is shown again, and
# own edits are kept with a word about it.
mkdir "$DIR/shared"
printf 'shared start\n' > "$DIR/shared/a.txt"
printf 'other file\n' > "$DIR/shared/b.txt"
sized mine "$DIR/shared" 132 24 "$BIN --socket $DIR/shared/s a.txt"
editing mine a.txt
start theirs "$DIR/shared" "$BIN tui --socket $DIR/shared/s $DIR/shared/a.txt"
editing theirs a.txt
keys mine : 'e b.txt' Enter
shown mine '^other file'
keys theirs ggA ' THEIRS' Escape : w Enter
shown theirs 'written' bottom
keys mine : 'e a.txt' Enter
shown mine '^shared start THEIRS *$'
# A reader who typed nothing follows what is not saved yet, and what was
# saved since; only leaving with the server is held back.
keys mine : 'e b.txt' Enter
shown mine '^other file'
keys theirs ggA ' DRAFT' Escape
shown theirs 'THEIRS DRAFT'
# The text is on their screen alone until the insert ends.
vanished theirs '-- INSERT --' 'the insert did not end'
keys mine C-^
shown mine '^shared start THEIRS DRAFT *$'
shown mine '\[+\]' bottom
# This editor runs the server, so its text would go for both.
keys mine : q Enter
shown mine 'E37: .* by another Client: "a.txt"' bottom
keys mine : 'e b.txt' Enter
shown mine '^other file'
keys theirs u : w Enter
shown theirs '^shared start THEIRS *$'
keys mine C-^
shown mine '^shared start THEIRS *$'
pane="$("${TMUX[@]}" capture-pane -p -t mine)"
! grep -qF '[+]' <<< "$pane" || fail 'a reader has unsaved edits'
keys theirs ggA ' AGAIN' Escape : w Enter
shown theirs 'THEIRS AGAIN'
shown theirs 'written' bottom
keys mine ggA ' MINE' Escape : 'e a.txt' Enter
shown mine 'W12: changed in another Client' bottom
shown mine '^shared start THEIRS MINE *$'
keys mine : 'e! a.txt' Enter
shown mine '^shared start THEIRS AGAIN *$'
keys theirs : q Enter
ended theirs
keys mine : 'qa' Enter
ended mine
[[ "$ENDED" == 0 ]] || fail 'the first of two Clients did not quit'

# Two Clients on one plan file: `upstream` says what the one does where
# the other changed its text. A change on the disk is asked under every
# value.
shares="$DIR/shares"
mkdir "$shares"
"$BIN" server --root / --socket "$DIR/run/shares.sock" \
    > "$DIR/shares.log" 2>&1 &
SERVER_PID=$!
for ((i = 0; i < 200; i++)); do
    [[ -S "$DIR/run/shares.sock" ]] && break
    sleep 0.01
done
for value in ask follow keep; do
    plan="$shares/$value.md"
    printf 'plan\n' > "$plan"
    for role in agent person; do
        sized "$role" "$shares" 132 24 \
            "$BIN tui --socket $DIR/run/shares.sock $value.md"
        editing "$role" "$value.md"
    done
    keys person ":set upstream=$value" Enter
    shown person "upstream: .*$value" bottom
    keys agent O 'agent line' Escape
    shown agent '^agent line'
    case "$value" in
        ask)
            keys person x
            shown person 'W12: changed in another Client' bottom
            shown person '^lan'
            keys person ':e!' Enter
            ;;
        follow) shown person "now shows another Client's text" bottom ;;
        keep)
            keys person x
            shown person "keeps mine over another Client's text" bottom
            shown person '^lan'
            keys person u
            ;;
    esac
    shown person '^agent line'
    sed -i 's/plan/outside/' "$plan"
    keys person ':w' Enter
    shown person 'changed since reading it!!!' bottom
    [[ $(cat "$plan") == outside ]] || fail "$value: the write was forced"
    for role in agent person; do
        keys "$role" ':qa!' Enter
        ended "$role"
        [[ "$ENDED" == 0 ]] || fail "$value: $role did not quit"
        "${TMUX[@]}" kill-session -t "$role"
        rm "$DIR/exit-$role"
    done
done
# A quit typed right behind the save of a kept edit stays once, as the disk
# has lost the other text. Typed after the row was shown, it leaves.
plan="$shares/leave.md"
for ways in behind after moved; do
    printf 'plan\n' > "$plan"
    for role in agent person; do
        sized "$role" "$shares" 132 24 \
            "$BIN tui --socket $DIR/run/shares.sock leave.md"
        editing "$role" leave.md
    done
    keys person ':set upstream=keep' Enter
    shown person 'upstream: .*keep' bottom
    keys agent O 'agent line' Escape ':w' Enter
    shown agent 'written' bottom
    case "$ways" in
        behind) typed=(x ':w' Enter ':q' Enter) ;;
        after) typed=(x ':w' Enter) ;;
        # The row is still there though a key ran behind the save.
        moved) typed=(x ':w' Enter j k) ;;
    esac
    "${TMUX[@]}" send-keys -t person "${typed[@]}"
    shown person 'written over edits elsewhere: u shows them' bottom
    [[ $(cat "$plan") == lan ]] || fail "$ways: the save did not land"
    if [[ $ways == behind ]]; then
        keys person u
        shown person '^agent line'
        keys person ':q!' Enter
    else
        keys person ':q' Enter
    fi
    keys agent ':qa!' Enter
    for role in agent person; do
        ended "$role"
        [[ "$ENDED" == 0 ]] || fail "$ways: $role did not quit"
        "${TMUX[@]}" kill-session -t "$role"
        rm "$DIR/exit-$role"
    done
done
kill -KILL "$SERVER_PID"
wait "$SERVER_PID" 2>/dev/null || true
unset SERVER_PID
rm -r "$shares"
