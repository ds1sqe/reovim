#!/usr/bin/env bash
# Sourced by smoke.sh with its private tmux server.
# A search to the last line and changes on every line of a large file,
# each one step of undo.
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
keys large : 'g/r0w/s/0ne/1/' Enter
shown large '^1 r0w'
keys large u : 'g/r0w/d' Enter
shown large 'f  1:1  r'
keys large u
shown large '^0ne r0w'
keys large : wq Enter
ended_saving large
[[ "$ENDED" == 0 ]] || fail 'the large file did not quit'
cmp -s "$DIR/large/want" "$DIR/large/f" || fail 'the large file changed wrongly'

# Past 16 MiB there are no folds; the text is there to read and edit.
{ yes 'one row of the orchard' || true; } | head -n 912000 > "$DIR/large/g"
{ printf 'top '; cat "$DIR/large/g"; echo 'the end'; } > "$DIR/large/want"
start huge "$DIR/large" "$BIN g"
shown huge 'No folds: the text is too large' bottom
shown huge '^one row of the orchard'
editing huge g
keys huge i 'top ' Escape G
shown huge 'g  912000:' bottom
keys huge o 'the end' Escape : w Enter
saved huge
keys huge : q Enter
ended huge
[[ "$ENDED" == 0 ]] || fail 'the file of 20 MiB did not quit'
cmp -s "$DIR/large/want" "$DIR/large/g" || fail 'the file of 20 MiB changed'

# As large as a text gets: a change at either end again and again, one
# taken back, and what was typed is what is written.
{ yes 'one row of the orchard' || true; } | head -n 2735000 > "$DIR/large/h"
echo 'the end' >> "$DIR/large/h"
{
    printf 54321
    head -n 2735000 "$DIR/large/h"
    echo '4321the end'
} > "$DIR/large/want"
start largest "$DIR/large" "$BIN h"
editing largest h
for n in 1 2 3 4 5; do
    keys largest g g 0 i "$n" Escape
    shown largest "^$n.*one row"
    keys largest G 0 i "$n" Escape
    shown largest "^$n.*the end"
done
keys largest u
shown largest '^4321the end'
keys largest : w Enter
saved largest
keys largest : q Enter
ended largest
[[ "$ENDED" == 0 ]] || fail 'the file of 60 MiB did not quit'
cmp -s "$DIR/large/want" "$DIR/large/h" || fail 'the file of 60 MiB changed'
rm -r "$DIR/large"
