# An unreadable directory leaves an editable draft at startup.
mkdir "$DIR/locked" "$DIR/empty"
touch "$DIR/locked/inside"
chmod 000 "$DIR/locked"
start locked "$DIR" "$BIN locked"
shown locked 'list directory locked: Denied' bottom
keys locked i working Escape
shown locked '^working'
keys locked ':q!' Enter
ended locked
[[ "$ENDED" == 0 ]] || fail "unreadable startup directory prevented quit"

# Defaults must leave one opening notice that a successful retry clears.
start retry "$DIR" "$BIN locked"
shown retry 'list directory locked: Denied' bottom
history="$("$BIN" cli cat /session/1/client/1/self/notifications/history)"
chmod 700 "$DIR/locked"
keys retry ':e locked' Enter
shown retry '^inside'
row="$("${TMUX[@]}" capture-pane -p -t retry | tail -n 1)"
[[ "$row" != *Denied* ]] || fail "startup retry kept $row"
[[ "$(grep -Fc 'list directory locked: Denied' <<< "$history")" == 1 ]] \
    || fail "expected one opening error in $history"
keys retry ':qa!' Enter
ended retry
[[ "$ENDED" == 0 ]] || fail "startup retry prevented quit"
chmod 000 "$DIR/locked"

# Opening the same directory from a file keeps that file in focus.
echo original > "$DIR/beside"
start beside "$DIR" "$BIN beside"
editing beside beside
keys beside ':e locked' Enter
shown beside 'list directory locked: Denied' bottom
keys beside I kept Escape
shown beside '^keptoriginal'
if "$BIN" cli ls "/module/fs/root$DIR/locked" > "$DIR/denied" 2>&1; then
    fail "cli listed an unreadable directory"
else
    [[ "$?" == 2 ]] || fail "unexpected cli exit for a refused listing"
fi
grep -q "coreutils.ls: Denied" "$DIR/denied" || fail "cli missed Denied"
chmod 700 "$DIR/locked"
keys beside ':e locked' Enter
shown beside '^inside'
row="$("${TMUX[@]}" capture-pane -p -t beside | tail -n 1)"
[[ "$row" != *Denied* ]] || fail "retry kept $row"
listed="$("$BIN" cli ls "/module/fs/root$DIR/locked")"
[[ "$listed" == inside ]] || fail "cli retry listed $listed"
shown beside '^locked  1:1  \[readonly\]' bottom
chmod 000 "$DIR/locked"
keys beside j
shown beside 'list directory: Denied' bottom
chmod 700 "$DIR/locked"
touch "$DIR/locked/added"
keys beside k
shown beside '^added'
row="$("${TMUX[@]}" capture-pane -p -t beside | tail -n 1)"
[[ "$row" != *Denied* ]] || fail "refresh kept $row"
keys beside ':qa!' Enter
ended beside
[[ "$ENDED" == 0 ]] || fail "listing retry prevented quit"

start empty "$DIR" "$BIN empty"
shown empty '^empty  1:1  \[readonly\] All$' bottom
shown empty '^\.\./'
keys empty ':qa!' Enter
ended empty
[[ "$ENDED" == 0 ]] || fail "empty directory prevented quit"
