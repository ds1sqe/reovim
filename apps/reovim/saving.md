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

Quitting waits for the server to finish installing a sealed copy, even if
the editor that sent it has disconnected. A power failure or killing the
server with `kill -9` during a write in place can leave a mix of old and
new text. Look beside the file for the complete copy named `NAME.PID~`,
where PID is the server's process number.
