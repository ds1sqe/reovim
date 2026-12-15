# Read the completed copy through each name, including the link itself.
ln -s through.md "$DIR/refusals/alias.md"
printf 'older text\n' > "$DIR/refusals/through.md"
keys author ':w alias.md' Enter
shown author 'E13: File exists' bottom
keys author ':w! alias.md' Enter
shown author 'written' bottom
holds "$DIR/refusals/through.md" 'my-plan'
[[ -L "$DIR/refusals/alias.md" ]] || fail "named copy replaced a link"
holds "$DIR/refusals/alias.md" 'my-plan'
printf 'old text\n' > "$DIR/refusals/shared.md"
ln "$DIR/refusals/shared.md" "$DIR/refusals/hard.md"
keys author ':w hard.md' Enter
shown author 'E13: File exists' bottom
keys author ':w! hard.md' Enter
shown author 'written' bottom
holds "$DIR/refusals/hard.md" 'my-plan'
holds "$DIR/refusals/shared.md" 'my-plan'
