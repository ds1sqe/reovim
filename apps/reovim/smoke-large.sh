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

# One line of 10 MB, as in a file a tool wrote: only the part in the
# window is drawn.
{ yes '{"key":[1,2,3]},' || true; } | head -n 625000 | tr -d '\n' \
    > "$DIR/large/line"
{ head -c 9999999 "$DIR/large/line"; echo; } > "$DIR/large/want"
echo >> "$DIR/large/line"
start line "$DIR/large" "$BIN line"
editing line line
keys line '$'
shown line 'line  1:10000000  r' bottom
keys line x
shown line 'line  1:9999999  r' bottom
keys line : w Enter
saved line
keys line : q Enter
ended line
[[ "$ENDED" == 0 ]] || fail 'the file of one long line did not quit'
cmp -s "$DIR/large/want" "$DIR/large/line" || fail 'the long line changed'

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

# Ten files of 40 MB one after another, more than may be open together:
# those that are saved make way, the one that is not stays.
mkdir "$DIR/ten"
echo small > "$DIR/ten/unsaved"
{ yes "$(printf 'x%.0s' {1..63})" || true; } | head -c 40000000 > "$DIR/ten/f0"
for i in {1..9}; do cp "$DIR/ten/f0" "$DIR/ten/f$i"; done
start ten "$DIR/ten" "$BIN unsaved"
editing ten unsaved
keys ten c w kept Escape
for i in {0..9}; do
    keys ten ": e f$i" Enter
    [[ "$i" -lt 6 ]] || shown ten 'closed f[0-9] to make room'
    editing ten "f$i"
    [[ $((i % 3)) == 0 ]] || continue
    keys ten c w "file$i" Escape : w Enter
    saved ten
done
keys ten ': e unsaved' Enter
shown ten '^kept'
keys ten u
shown ten '^small'
keys ten ': e f0' Enter
shown ten '^file0'
keys ten : q a ! Enter
ended ten
[[ "$ENDED" == 0 ]] || fail 'the editor did not quit after ten large files'
for i in 0 3 6 9; do
    [[ "$(head -c 6 "$DIR/ten/f$i")" == "file$i" ]] || fail "f$i was not saved"
done
rm -r "$DIR/ten"

# A long command shows how far it is, takes Ctrl-C with what it did so
# far as one change, and ends with the editor on a signal.
mkdir "$DIR/long"
row="$(printf 'a%.0s' {1..60})"
{ echo top; { yes "$row" || true; } | head -n 100000; } > "$DIR/long/f"
cp "$DIR/long/f" "$DIR/long/want"
start long "$DIR/long" "$BIN f"
editing long f
# The pattern tries each row in many ways, for nothing.
for line in '%' 'g/./' 'g/./.'; do
    keys long : "${line}s/top\\|a*a*a*c/x/" Enter
    # The choice of a `:g` comes first, and then its command.
    shown long ':s  [0-9.]*%\|:g  [0-9]* lines left'
    keys long C-c
    shown long Interrupted bottom
    keys long g g
    shown long '^x  '
    keys long u
    shown long '^top  '
done
keys long q a A . Escape j q u g g 99999@a
shown long '^aa*\.  '
# Ctrl-C does not wait behind what was typed before it.
"${TMUX[@]}" send-keys -t long -l "$(printf 'j%.0s' {1..1000})"
keys long C-c
shown long Interrupted bottom
keys long : q ! Enter
ended long
[[ "$ENDED" == 0 ]] || fail 'the editor did not quit after long commands'

# The terminal is read once the editor let it go, before the pane's own
# shell ends.
for signal in TERM HUP INT; do
    start "long$signal" "$DIR/long" "(echo \$BASHPID > pid; exec $BIN f); \
        code=\$?; stty -a > stty; (exit \$code)"
    editing "long$signal" f
    keys "long$signal" : '%s/a*a*a*c/x/' Enter
    shown "long$signal" ':s  [0-9.]*%'
    kill -s "$signal" "$(< "$DIR/long/pid")"
    ended "long$signal"
    [[ "$ENDED" == 1 ]] || fail "SIG$signal in a long command: exit $ENDED"
    grep -q ' icanon' "$DIR/long/stty" || fail "tty left raw after SIG$signal"
    alternate="$("${TMUX[@]}" display -p -t "long$signal" '#{alternate_on}')"
    [[ "$alternate" == 0 ]] || fail "alternate screen left on: SIG$signal"
    cmp -s "$DIR/long/want" "$DIR/long/f" || fail "SIG$signal wrote the file"
done

# A press in the other window waits, with the keys after it, for a macro
# to end: its keys belong to the window it began in.
for name in one two; do
    { yes "$name" || true; } | head -n 3000 > "$DIR/long/$name"
done
{ echo zone; tail -n +2 "$DIR/long/one"; } > "$DIR/long/want-one"
sed '1,2001s/$/!/' "$DIR/long/two" > "$DIR/long/want-two"
start press "$DIR/long" "$BIN one"
editing press one
keys press : 'vsplit two' Enter
shown press '^two'
keys press q a A ! Escape j q
shown press '^two!'
keys press 2000@a
"${TMUX[@]}" send-keys -t press -l $'\e[<0;60;3M\e[<0;60;3m'
keys press g g 0 i z Escape
shown press zone
keys press : wqa Enter
ended_saving press
[[ "$ENDED" == 0 ]] || fail 'the editor did not quit after a held press'
for name in one two; do
    cmp -s "$DIR/long/want-$name" "$DIR/long/$name" \
        || fail "a press in a long macro: $name"
done
rm -r "$DIR/long"
