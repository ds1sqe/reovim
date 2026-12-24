#!/usr/bin/env bash
# Sourced by smoke.sh with its private tmux server.
# Each form of a reference from the shell, and the manual's own function
# for a place from outside.
mkdir "$DIR/places"
printf '\té漢 word abc %d\n' {1..20} > "$DIR/places/a"
cp "$DIR/places/a" "$DIR/places/b"
placed=/session/1/client/1/self

# The second argument opens `a` at the place that the third one names.
opens() {
    start "$1" "$DIR/places" "$BIN '$2'"
    editing "$1" a
    [[ "$("$BIN" cli cat "$placed/vim/point")" == "$DIR/places/a:$3" ]] \
        || fail "$2 opened $("$BIN" cli cat "$placed/vim/point")"
    keys "$1" Escape ':qa!' Enter
    ended "$1"
}
opens form1 a:12 12
opens form2 a:12:9 12
opens form3 a:12-14 12-14
opens form4 a:12.9-11 12.9-11
opens form5 a:12.9-14.2 12.9-14.2
opens form6 '`a:12.9-11`: error: x/y' 12.9-11

start places "$DIR/places" "$BIN a:3 b:4-6"
editing places a
shown places 'a  3:'
keys places ':bn' Enter
shown places 'b  4:.*VISUAL LINE'

eval "$(sed -n '/^show() {/,/^}/p' "$ROOT/apps/reovim/references.md")"
reovim() { "$BIN" "$@"; }
show "$placed" "$DIR/places/a:12.9-11" || fail 'the place was not opened'
shown places 'a  12:.*VISUAL'
show "$placed" "$DIR/places/a:14" || fail 'not opened over a selection'
shown places 'a  14:'
keys places i
show "$placed" "$DIR/places/b:7" || fail 'not opened from Insert mode'
shown places 'b  7:'
! show "$placed" "$DIR/places/a:zz" || fail 'a place that is none passed'
! show "$placed" "$DIR/places/none/a:3" || fail 'a missing file passed'
unset -f reovim show opens
keys places Escape ':qa!' Enter
ended places
[[ "$ENDED" == 0 ]] || fail 'the places pane did not quit'
