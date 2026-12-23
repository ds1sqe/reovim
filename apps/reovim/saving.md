# Saving files and copies

Use `:w NAME` to write a copy. Use `:w! NAME` to replace an existing file.
A symbolic link stays in place. The editor follows the link and builds the
copy beside the file it points to. If the directory cannot hold a temporary
file, the editor refuses the write and names the directory.

For ordinary saves and copies, the server replaces the file by rename
when that keeps its owner, group, mode and other names. A file with several
hard links, or one whose attributes a rename would change, is written in
place. Every name continues to refer to the same file. A write can clear
special mode bits. The editor restores them and reports any failure.

A streamed save that still reads from the original file requires a rename.
If the editor cannot keep the owner, group or mode, use `:w OTHERNAME`
to save under another name. A plain file loaded in full can still be
saved in place without a temporary file if its directory is unwritable.
In that case a failed write can leave partial text without a disk copy.

If a staged write fails in place, check E212 or `:messages` for the path
of the complete copy. Keep that copy until you have checked the file and
recovered your edits. The buffer keeps its modified mark.

## A file another program has changed

`:w` refuses to write over a file that another program has changed since
it was read, from the text and from a view that `:mount hex` shows. Your
edits stay in the buffer. `:w!` writes them over the file and `:e!` loads
the file again. The editor compares the file, its size and its time, so a
file saved again with the same bytes counts as changed.

A file over 64 MiB is read from disk as you move. If another program
writes into it in place, the old bytes are gone and `:w!` has nothing to
write: `W12: changed by another program. :e! takes theirs`. Loading such
a file again also ends its undo history. A large save looks at the file
once more after the last byte is copied. Then it waits for the disk to
store the copy and puts it in place. A change made during that time is
not seen and is lost. The wait is a good part of the whole save, and
longer on a busy disk.

## A file that is not UTF-8

A byte that is not UTF-8 is shown as `�`. Such a text can be read and
saved, and `:w NAME` and `:1,3w NAME` copy its own bytes. It takes no
edit, from keys, a command or a program that edits the draft: `not
UTF-8: :mount hex edits its bytes`. Once the last bad byte is gone, the
text takes edits again. A text beside the view that mended the file, in
another window or Client, says `W12` at the next edit; `:e!` loads the
mended text there. A save adds no newline to such a file. A yank holds
the `�` it was shown and says so.

## Leaving during a save

At the start of a Normal command, `ZQ`, `:q!`, `:qa!` and `:cq` can stop
a write. They may pass queued plain motions. An edit, a prompt or a
mapping already under way still takes its keys first. If a binding stops
matching, Vim gives back the keys it did not use. For example, binding
`Zx` still lets `ZQ` quit. A shorter quit binding can also win when its
wait for another key ends. `ZZ` and `:wq` wait for the write to finish.

Until the server accepts the complete copy (the seal), leaving stops the
stream, removes its temporary and keeps the old file. A write sent as
one block is sealed from the start. A sealed write finishes even if its
window closes. When a split remains, read `/self/vim/saving` for the same
save number. A stopped write reports `failed` with the reason `cancelled`.
A sealed write reports its actual result when it arrives.

If the Client is in a frame that cannot wait for a server reply, it
can still stop a write before requesting the bytes. Once it has asked
the server to capture them, closing a split lets that save finish.
The remaining window gets the result on the same save number.

When the hosting editor exits by force, it skips asking attached editors
about their writes. Their unsealed copies are dropped on disconnect.
Ordinary quits wait for attached editors. A remote editor receiving
SIGTERM, SIGHUP or SIGINT while waiting for a reply restores the terminal
and exits even if the server has stopped.

## Installation and cleanup

Quitting waits for the server to finish installing a sealed copy, even if
the editor that sent it has disconnected. A power failure or killing the
server with `kill -9` during a write in place can leave a mix of old and
new text. Look beside the file for the complete copy named
`NAME.PID.NUMBER~`. PID is the server's process number. Each stage gets
a new number. The editor skips occupied names and the destination itself.
Only the NAME part of a temporary may be shortened, at a UTF-8 boundary,
to keep the name within 255 bytes.

Before installing or removing a temporary the editor checks that the
name still refers to the file it created. If another program renames
a file onto that name between the check and the operation, the editor
can still install or remove that other file.

If a Client leaves before sealing a copy, a new write to that destination
waits for the earlier worker to finish cleanup. A live or sealed write
keeps the destination until it finishes. If a link now leads elsewhere
after the wait, the new write reports Gone.

A directory can become read-only during a copy. If the editor cannot
remove the partial file, it tries again through the original directory
on the next write to that destination. A successful write that leaves
a partial says `written (could not remove an earlier partial copy NAME)`.
The notice also appears in `:messages`.

The server keeps up to 64 pending cleanups. Each save and cleanup checks
for partials removed or replaced by another program and releases their
handles. An idle server may keep the handles until the next save or exit.
At the limit the oldest partial outside an active cleanup stays on disk
and its name appears in `/sys/log`. If all 64 are in use, the new
partial stays and the log names it instead.
