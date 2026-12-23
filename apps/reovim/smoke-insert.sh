# Enter in a block insert copies an indent. The inserts after it neither
# take characters before the cursor nor end the editor.
printf '  hello\n' > "$DIR/indent.txt"
start indent "$DIR" "$BIN indent.txt"
editing indent indent.txt
keys indent 0 l l l C-v A Enter Escape i Escape
shown indent '^  he *$'
shown indent '^  llo *$'
shown indent '2:1 ' bottom
keys indent G '$' C-v A Enter Escape i Escape i X Escape
shown indent '^X *$'
keys indent ':wq' Enter
ended_saving indent
[[ "$ENDED" == 0 ]] || fail "an insert after a block insert ended the editor"
printf '  he\n  llo\nX\n' | cmp - "$DIR/indent.txt" \
    || fail "an insert after a block insert changed the text"

# A counted Replace too long to repeat says so, and the file it writes is
# the text that was shown: the copied indent is gone from both.
printf '    abc\nnext\n' > "$DIR/replace.txt"
printf -v LONG 'q%.0s' {1..260}
start replace "$DIR" "$BIN replace.txt"
editing replace replace.txt
keys replace "\$9999999999R$LONG" Enter Escape
shown replace 'E: count too large: the change is over 15 MiB' bottom
keys replace ':wq' Enter
ended_saving replace
[[ "$ENDED" == 0 ]] || fail "a Replace over the limit ended the editor"
printf '    ab%s\n\nnext\n' "$LONG" | cmp - "$DIR/replace.txt" \
    || fail "a Replace over the limit wrote text that was not shown"

# A macro over whole lines runs on each of them, one step of undo.
printf 'one\ntwo\nthree\nfour\n' > "$DIR/lines.txt"
start lines "$DIR" "$BIN lines.txt"
editing lines lines.txt
keys lines q a 0 x A '!' Escape q j V j j @ a
shown lines '^wo!'
shown lines '^hree!'
shown lines '^our!'
keys lines u
shown lines '^two'
shown lines '^four'
keys lines k V G @ a ':wq' Enter
ended lines
[[ "$ENDED" == 0 ]] || fail "a macro over lines ended the editor"
printf 'e!!\nwo!\nhree!\nour!\n' | cmp - "$DIR/lines.txt" \
    || fail "a macro over lines changed the text wrongly"

# A count that asks for more than one change may hold is refused: the
# editor stays, and so does what was typed before it.
printf 'one\ntwo\n' > "$DIR/repeated.txt"
start repeated "$DIR" "$BIN repeated.txt"
editing repeated repeated.txt
keys repeated i kept Escape y y 9999999999p
shown repeated 'E: count too large: the change is over 15 MiB' bottom
keys repeated v
shown repeated 'VISUAL' bottom
keys repeated 9999999999p
shown repeated 'E: count too large: the change is over 15 MiB' bottom
keys repeated 0 2 p ':w' Enter
saved repeated
keys repeated ':q' Enter
ended repeated
[[ "$ENDED" == 0 ]] || fail "a huge count ended the editor"
printf 'keptone\nkeptone\nkeptone\ntwo\n' | cmp - "$DIR/repeated.txt" \
    || fail "a huge count changed the text"

# A pattern over the end of a line joins the lines, in the file too.
printf 'one\n\ntwo\n  three\nfour' > "$DIR/join.txt"
start join "$DIR" "$BIN join.txt"
editing join join.txt
keys join ':2s/\n//' Enter ':%s/e\_s\+\(t\)/e, \1/' Enter
shown join '^one, two *$'
shown join '1:1 ' bottom
printf 'one, two\n  three\nfour\n' > "$DIR/joined.txt"
keys join ':w' Enter
on_disk cmp -s "$DIR/joined.txt" "$DIR/join.txt" \
    || fail "lines a pattern joined were not written so"
keys join ':%s/\n//' Enter ':wq' Enter
ended_saving join
[[ "$ENDED" == 0 ]] || fail "a join over every line ended the editor"
printf 'one, two  threefour\n' | cmp - "$DIR/join.txt" \
    || fail "a join over every line wrote other bytes"

# Three big files leave the Server no room for a second change. What is
# typed then stays, unsaved, and nothing writes or leaves without it.
mkdir "$DIR/full"
for FULL in a b c; do
    head -c 14000000 > "$DIR/full/$FULL.txt" \
        < <(yes '0123456789 abc 0123456789')
done
cp "$DIR/full/a.txt" "$DIR/full/as-it-was"
start full "$DIR/full" "$BIN a.txt b.txt c.txt"
editing full a.txt
keys full x
keys full x
keys full ihello Escape
shown full 'E: history full: change kept here, not stored' bottom
shown full 'hello'
for FULL in ':w' ':wq' ZZ ':wa'; do
    keys full "$FULL"
    [[ "$FULL" == ZZ ]] || keys full Enter
    shown full 'E: not written: history full' bottom
    keys full l
done
keys full ':q' Enter
shown full 'E37: No write since last change: history full' bottom
shown full 'hello'
cmp "$DIR/full/a.txt" "$DIR/full/as-it-was" \
    || fail "a refused save changed the file"
keys full ':w kept.txt' Enter
shown full 'written' bottom
[[ "$(head -c 5 "$DIR/full/kept.txt")" == hello ]] \
    || fail "a copy did not hold the refused text"
keys full u
shown full 'E: history full: change kept here, not stored' bottom
keys full ':w back.txt' Enter
shown full 'written' bottom
[[ "$(head -c 5 "$DIR/full/back.txt")" == 23456 ]] \
    || fail "undo did not take back the refused insert alone"
keys full u u
shown full ' r1 ' bottom
keys full C-r C-r C-r
shown full 'hello23456789 abc'
keys full ':e b.txt' Enter
editing full b.txt
keys full ':wa' Enter
shown full 'E: "a.txt" not written: history full' bottom
keys full ':qa!' Enter
ended full
[[ "$ENDED" == 0 ]] || fail "a forced quit with refused text failed"
rm -r "$DIR/full"
