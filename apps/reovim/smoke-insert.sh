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
ended indent
[[ "$ENDED" == 0 ]] || fail "an insert after a block insert ended the editor"
printf '  he\n  llo\nX\n' | cmp - "$DIR/indent.txt" \
    || fail "an insert after a block insert changed the text"
