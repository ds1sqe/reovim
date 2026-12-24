#!/usr/bin/env bash
# Sourced by smoke.sh with its private tmux server.
# Window mode keeps the keyboard across splits, swaps and close.
mkdir "$DIR/tiles"
printf 'tile-start\nsecond\n' > "$DIR/tiles/plan.md"
start tiles "$DIR/tiles" "$BIN plan.md"
editing tiles plan.md
# Type a key that must not move the cursor. Nothing on the pane tells that
# it was taken, so leave window mode with a key behind it, and come back.
tile_stays() {
    local at="col == $col && row == $row"
    keys tiles "$1" Escape
    shown tiles 'plan.md  1:1  r1 All *$' bottom
    stands tiles "$at" "$2"
    keys tiles Space w
    shown tiles 'WINDOW' bottom
}
keys tiles Space
shown tiles 'w  windows'
shown tiles 'g  git'
shown tiles 't  toggles'
keys tiles t
shown tiles 'w  wrap  on → off'
keys tiles Escape Space w
shown tiles 'WINDOW'
shown tiles 'Leave window mode'
pane="$("${TMUX[@]}" capture-pane -p -t tiles)"
[[ "$pane" != *'o  Close the others'* ]] || fail "one tile offered only"
# A terminal can send Escape and j together as Alt-j.
keys tiles M-j
shown tiles 'plan.md  2:1  r'
keys tiles g g Space w
shown tiles 'WINDOW'
keys tiles '|'
shown tiles 'tile-start.*tile-start'
stands tiles 'col >= 40' "split did not focus the right tile"
right="$col" top="$row"
tile_stays l "l moved past the right edge"
keys tiles '-'
shown tiles '^ *│tile-start'
stands tiles 'col == right && row > top' "split did not focus below"
tile_stays j "j moved past the bottom"
keys tiles H '='
# Equal columns have their border one cell further right.
shown tiles "^tile-start \{$((right - 10))\}│tile-start"
stands tiles 'col < right && row == top' "swap did not carry focus left"
pane="$("${TMUX[@]}" capture-pane -p -t tiles)"
grep -q 'tile-start.*tile-start' <<< "$pane" || fail "top tiles missing"
grep -q '^ *│tile-start' <<< "$pane" || fail "lower right tile missing"
keys tiles c Escape
shown tiles 'plan.md  1:1  r1 All *$' bottom
pane="$("${TMUX[@]}" capture-pane -p -t tiles)"
[[ "$pane" != *WINDOW* ]] || fail "Escape left window mode active"
mapfile -t starts < <(grep 'tile-start' <<< "$pane")
[[ "${#starts[@]}" == 2 && "${starts[0]}" == "${starts[1]}" &&
    "${starts[0]}" != *tile-start*tile-start* ]] \
    || fail "closing the left tile did not leave two full-width rows"
keys tiles Space w '|' Escape
keys tiles j i X BSpace C-h L
shown tiles 'Ltile-start'
stands tiles 'col < right && row == top' \
    "insert did not continue on the left"
shown tiles 'INSERT'
keys tiles Escape : w Enter
holds "$DIR/tiles/plan.md" $'Ltile-start\nsecond'
keys tiles : q a Enter
ended_saving tiles
[[ "$ENDED" == 0 ]] || fail "window mode pane did not quit"

# Different file names prove that each frame follows the focus key.
printf 'left-file\nnext\n' > "$DIR/tiles/left.txt"
printf 'right-file\nnext\n' > "$DIR/tiles/right.txt"
sized growth "$DIR/tiles" 200 40 "$BIN right.txt"
editing growth right.txt
keys growth : 'vsplit left.txt' Enter
editing growth left.txt
shown growth '^.\{124\}│.*right-file'
keys growth C-l
editing growth right.txt
shown growth '^.\{75\}│.*right-file'
keys growth C-h
editing growth left.txt
shown growth '^.\{124\}│.*right-file'
keys growth : 'set noautoresize' Enter
shown growth 'autoresize: off' bottom
keys growth C-l
editing growth right.txt
shown growth '^.\{124\}│.*right-file'
keys growth C-h j
shown growth 'left.txt  2:1  r' bottom
shown growth '^.\{124\}│.*right-file'
keys growth : qa Enter
ended growth
[[ "$ENDED" == 0 ]] || fail "focused tiles did not quit"

# A 110-cell Markdown table and a 40-cell tree cannot share 120 columns.
mkdir "$DIR/wide"
wide_row="|$(printf '%0108d' 0 | tr 0 x)|"
printf 'start\n\n| h |\n|---|\n%s\n\nshort\n' "$wide_row" \
    > "$DIR/wide/grid.md"
sized wide "$DIR/wide" 120 32 "$BIN grid.md"
editing wide grid.md
keys wide ':set nowrap' Enter Space e
shown wide 'wide .*start'
keys wide C-l
shown wide 'grid.md  1:1  r' bottom
keys wide 4 j
shown wide "^+\?$wide_row$"
shown wide 'zoom .*grid.md  5:1  r' bottom
keys wide 2 j
shown wide 'grid.md  7:1  r' bottom
shown wide 'wide .*start'
keys wide : qa Enter
ended wide
[[ "$ENDED" == 0 ]] || fail "restored tree did not quit"

# Eight changed files share a tab. Look for all eight lines in one frame
# both before leaving and after staging from outside the editor.
git_rows() {
    local mark=$1 n pane
    for n in {0..7}; do
        shown gitfiles "^${mark}EDIT p$n$"
    done
    pane="$("${TMUX[@]}" capture-pane -p -t gitfiles)"
    for n in {0..7}; do
        grep -qx "${mark}EDIT p$n" <<< "$pane" \
            || fail "missing ${mark}EDIT p$n in eight windows"
    done
}

git init -q "$DIR/gitfiles"
for n in {0..8}; do
    printf 'plan %s\noriginal\n' "$n" > "$DIR/gitfiles/p$n.txt"
done
git -C "$DIR/gitfiles" add p{0..8}.txt
for n in {0..8}; do
    printf 'plan %s\nEDIT p%s\n' "$n" "$n" > "$DIR/gitfiles/p$n.txt"
done
sized gitfiles "$DIR/gitfiles" 120 80 "$BIN p0.txt"
editing gitfiles p0.txt
keys gitfiles ':set nofocuscolumns' Enter ':set noautoresize' Enter
shown gitfiles 'autoresize: off' bottom
for n in {1..7}; do
    keys gitfiles ":sp p$n.txt" Enter
    editing gitfiles "p$n.txt"
done
git_rows '~'
keys gitfiles ':tabnew p8.txt' Enter
shown gitfiles '^~EDIT p8$'
git -C "$DIR/gitfiles" add p{0..7}.txt
keys gitfiles ':tabprevious' Enter
editing gitfiles p7.txt
git_rows ''
history="$("$BIN" cli cat /session/1/client/1/self/notifications/history)"
[[ "$history" != *NoSpace* ]] || fail "eight Git files refused: $history"
keys gitfiles ':qa' Enter
ended gitfiles
[[ "$ENDED" == 0 ]] || fail "eight Git files did not quit"
