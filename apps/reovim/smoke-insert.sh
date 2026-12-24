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
keys replace "\$400R$LONG" Enter Escape
shown replace 'E: Replace count exceeds replay budget' bottom
keys replace ':wq' Enter
ended_saving replace
[[ "$ENDED" == 0 ]] || fail "a Replace over the budget ended the editor"
printf '    ab%s\n\nnext\n' "$LONG" | cmp - "$DIR/replace.txt" \
    || fail "a Replace over the budget wrote text that was not shown"
