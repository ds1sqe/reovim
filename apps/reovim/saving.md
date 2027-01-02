# Saving files and copies

Use `:w NAME` to write a copy. Use `:w! NAME` to replace an existing file.
`:up` takes the same name, range and `!`, but writes only when the buffer
has changes or its file is not there. `~/` in NAME is the home directory. A
NAME on another host, as in `:w x1c:~/a.rs`, is refused, also with `!`, and
nothing is made; `./x1c:~/a.rs` is a file here
([references](references.md#between-hosts)).

`:w >> NAME` puts the lines behind what the file has, `:2,3w >> NAME` some of
them, and `:w >>` uses the file of the buffer. `:up` takes `>>` too. The buffer
keeps its name and its changes. A file that is not there is refused;
`:w! >> NAME` makes it. If the last line of the file has no end, the first new
one goes on it, as in Vim. If another program changes the file meanwhile, it
keeps its bytes and the row says to give the command again. A read-only file is
refused with E505, and `:w! >> NAME` appends to it. A file over 64 MiB and
lines of a view such as Hex are refused, also with `!`. Two limits come sooner,
where the file would be over 16 MiB with the new lines: `:w >>` to the buffer's
own file is refused, and so is a file with other hard links. `:w >> NAME` to
any other file goes on up to 64 MiB, if its directory takes a new file.

Vim gives some words of a `:w` another meaning. They make no file here:
`:w !cmd` runs no command, and `$VAR`, `%` and `#` are not expanded. The row
says so. For a file of that name write a backslash: `:w \!cmd`, `:w \$VAR`,
`:w \%.bak`, `:w a\#1`, `:w \>>x`. The same holds for `:up`, `:wq` and `:x`.
Tab writes the backslash where a name needs it.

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

`:w` refuses to write over a file that another program has changed since it
was read, from the text and from a view that `:mount hex` shows. Your edits
stay in the buffer. `:w!` writes them over the file and `:e!` loads the
file again. If no row has told of the change yet, the first `:w!`, `:wq!`,
`:x!` or `:wa!` refuses too and says so; the next one writes. Vim writes at
the first `!`. Here it asks once, because the `!` may have been typed for
another reason, and `u` does not bring back what another program wrote. A
file that changes while a `:w!` already runs is kept and told of in the same
way. One that is gone is written at once. The editor compares the file, its
size and its time, so a file saved again with the same bytes counts as
changed.

A file over 64 MiB is read from disk as you move. If another program
writes into it in place, the old bytes are gone: the editor holds only
the ones you typed, and would mix them with the new ones. So neither
`:w!` nor `:w OTHERNAME` can save your edits: `W12: changed on disk,
edits cannot be saved. :e! drops them: "NAME"`. That `:e!` loads the
file as it is now, also after `:umount`, and ends its undo history. The
same is said if the change comes during a save.

Another Client may have edits of the same file that nobody has saved.
Then `:e` and the first `:e!` show those edits and leave the file alone:
`W12: unsaved edits elsewhere: :e! drops them`. The next `:e!` loads the
file and drops them, and the row of the other Client says so. If you made
edits in between, it drops yours and shows theirs again, and the one after
it loads the file. If the other Client has typed more by then, you see that
first; if it has undone its edits, `:e` loads the file. If it went back
past what is saved and you see that text already, the first `:e!` loads the
file. `:e` never drops an edit. A text and a view that `:mount hex` shows
do the same.

A window that still shows older text changes nothing for the others: an
edit, `u`, `Ctrl-R` and `:w` say `W12`, until `:e!` loads the file. Edits
there are shown and not sent: you can type on, and `:q` asks for them.
Whatever changes no text works as ever: moving, searching, yanking, other
windows, tabs and files. A second window over the text shows it with those
edits. The last window of a Hex view with such edits stays until `:e!`, as
they would go with it.
`:w!` writes the text such a window shows, as one change. If no `W12` has
told of the edit it goes over, it is refused once with that row, and so are
`:wq!`, `:x!` and `:wa!`; given again they write. If that replaced an edit
of another Client that was never shown here, the row says `written over
edits elsewhere: u shows them`, and after `:wa!` it names the file. A Hex
view or a file over 64 MiB cannot do that, and rows it has not loaded wait
too: its `W12` offers only `:e!`, and says so when that drops an edit made
there.

A new mode, owner, name or attribute leaves the bytes alone, so the file
is read and saved as before. New times, as `touch` sets them, look like a
write, and so does any change on a file system that reports none. A
program that writes through a memory mapping, puts the old time back and
keeps the file open looks like one that sets a mode: its write is not
noticed. The editor also hears of no write made on the far side of sshfs
or straight in the upper folder of an overlayfs. If the old time is put
back there and this side then sets a mode, new bytes are read as the old
ones. A large file with a second name cannot be saved in place: use
`:w OTHERNAME`.

Every save first writes a copy and waits for the disk to store it. That
takes some milliseconds for a small file and seconds for a large one on a
busy disk. Then `:w` looks at the file again and puts the copy in place
at once. A change made before that look refuses the save, also when the
file is new and another program has made it. A file removed by then is
written again. Linux swaps the names of the copy and the file in one
step, and the editor then looks at the file that came out. If it is not
the one you opened, the names are swapped back and the save is refused.
What another program saves by a rename is never lost so. One that has the
file open and writes into it in the moment of the swap can still lose
those bytes. Where the editor sees them, they stay in
`NAME.PID.NUMBER~`. If the names cannot be swapped back, as in a
directory that was made read-only just then, the save says an error, NAME
has your text and `NAME.PID.NUMBER~` the other program's file.

A file system that cannot swap names (some network ones) gets a plain
rename: a program that writes between the look and the rename loses its
change. `:w!` renames too and asks nobody. A file written in place,
because of its hard links, its owner or its directory, has no rename: a
program that writes while the bytes go in mixes with them. A mode set
while the copy is stored is kept. One set in the moment the names are
swapped can be lost.

## Another editor changes the text you see

The option `upstream` says what this editor does when another one on the
same server has changed a text that it shows. Set it with
`:set upstream=follow`, or in your script. Each editor has its own value,
which `cat /self/vim/options/upstream` reads.

- `ask` (the default): your window shows the older text until you edit it,
  save it or type `u`. Then the row says `W12` and names the ways out.
- `follow`: your window shows the other text at once and the row says so. It
  waits while you insert, select or are inside a command. If you typed `u`
  just before the text came, that `u` is not run. `:wa` leaves a file alone
  whose unsaved changes are all another editor's; `:w` in its window writes
  them. `:q` and `:wqa` ask only if no other editor holds them any more.
- `keep`: your edit goes over the other text, as with `:w!` but without a
  save, and the row says so. One `u` shows the other text. The next save says
  `written over edits elsewhere: u shows them`, unless you have been back to
  that text. `:wq`, `:x`, `ZZ` and `:wqa` save, say it and stay this once, as
  the disk no longer has the other text; the same command again leaves.
  So does `:q` typed behind the save before that row was shown. `:q!`, `:qa!`,
  `ZQ` and `:cq` always leave.

These two can meet: you `follow`, and an editor with `keep` still shows older
text. Its next edit goes over what you typed and saved, and your window shows
that at once. The row says only that another editor's text is shown; one `u`
brings yours back.

An edit of your own that is not saved is never followed over: the window asks.
So does `keep` when another program has changed the file as well, as `u` could
not bring that text back; the row then says `and on disk`. A view that
`:mount hex` shows, and a file over 64 MiB, ask under every value. No value
looks at the disk by itself: `:checktime` does.

## A file that is not UTF-8

A byte that is not UTF-8 is shown as `�`. Such a text can be read and
saved, and `:w NAME` and `:1,3w NAME` copy its own bytes. It takes no
edit, from keys, a command or a program that edits the draft: `not
UTF-8: :mount hex edits its bytes`. Once the last bad byte is gone, the
text takes edits again. A text beside the view that mended the file, in
another window or Client, says `W12` at the next edit; `:e!` loads the
mended text there. A save adds no newline to such a file. A yank holds
the `�` it was shown and says so.

## Leaving another Client's unsaved text

A Client may leave text another one typed and did not save, as long as
that one still has the file open. Whoever is left alone with it is asked:
E37, or E89 for `:bd`. If two leave at the same moment, one of them is
asked. So is a Client that still shows text, with `[+]`, that its writer
has dropped with `:q!`. `:w` saves text another Client typed and says so.

The hosting editor takes the server with it, so it is asked about the
unsaved text of every Client, open here or not, and E37 names the files.
It waits for text that is just being saved, as it does for a save of its
own (below): Ctrl-C ends the wait and the editor stays, `:q!` typed then
leaves at once. If that save fails, it is asked, and also while a save
still waits for room beside others: it has not begun. The server knows
only what a Client has sent. Text of an insert that is still open, and an edit
refused with W12, are on that Client's screen alone: the hosting editor
is not asked about them, and they go when it leaves.

A save that has begun ends even if its Client dies, except for a file
over 64 MiB that is not wholly copied yet. If it fails, the text is
unsaved as before.

## Leaving during a save

Every save you ask for finishes before the keys typed after it run. `ZQ`,
`:q!`, `:qa!` and `:cq` wait too, so they end as they would after a fast
save. `:q!` throws away only changes that nobody asked to save, and
`:wqa` writes every file even if `:qa!` follows it at once.

If a save is refused or fails, the keys typed behind it are dropped, a paste as
a whole, and the editor stays open. The other files of a `:wa` or `:wqa` are
still written. The row says `not written: "NAME"` until the next key, even if
another file is written in the meantime. While a message says why, the names
stand beside it only if there is room for both. A long name loses its start, so
that the words stay. A buffer with no name is an exception: `:wa` passes over
it with E141, and the keys behind it run. A refused write of some lines, such
as `:2,3w NAME`, is no save of the buffer and drops nothing, unless the server
does not answer.

An edit can be refused too, when the server has no room for its history.
The text stays on the screen, unsaved, and keys typed behind it run. A save
asks the server again. If there is still no room it is refused like any
other: `E: not written: history full`. An edit that a Hex view cannot take is
taken back, and the keys behind it are dropped.

More keys can follow that were typed for the same text: the `up` of a `:up`
whose `:` was dropped would take back a change. So when a refused edit or save
has dropped keys, or finds a command half typed, the editor takes no key until
Esc or Ctrl-C. The row says `Refused, keys are dropped until Esc`. That Esc
does nothing else, and the mode is Normal after it. A click does nothing
meanwhile. When nothing was typed behind the refusal, the next key runs.

Only typed keys are dropped. A sourced file runs on after a refused `w`, as
in Neovim, so a `q!` on its next line leaves without the changes. It is the
same when a key is bound to `source`.

The row says `writing` for as long as a save runs. That includes a save that
cannot start yet, because another save of the same text runs or too many
files are being written. It starts by itself and needs no second `:w`.

While keys wait, the row says `waiting for write (4 queued), Ctrl-C stops
it`. The same words are in `/self/vim/pending`, and on its second line the
files that were not written. Type Ctrl-C to stop a save
that is slow or never ends. The editor takes it however many keys wait.
It drops the keys typed before the Ctrl-C, a quit among them, and the
files a `:wa` or `:wqa` had not begun. The row names what was not written,
and `:messages` has the full names. The buffers keep their changes, and
`:q!` then leaves. A Ctrl-C from a macro or a mapping does not count.

Until the server accepts the complete copy (the seal), Ctrl-C stops the
stream, removes its temporary and keeps the old file. The save in
`/self/vim/saving` then reports `failed` with the reason `cancelled`. A
write sent as one block is sealed from the start. Ctrl-C cannot stop a
sealed write, but the editor stops waiting for it and takes keys again.
Its result appears when it arrives, under the same save number, even if
its window or its Hex view is gone. Until then another save is refused with
`The last save is still finishing`. What you change after the Ctrl-C is in
no write, so a quit asks about it as usual. That includes an undo, because
the save still writes the undone change. If the text is the one that the
save writes, `:q` and `:qa` wait for the save, and Ctrl-C stops that wait
too. If the save fails, the editor stays open.

If you leave before the result, with `:q!` for example, the terminal comes
back at once and the editor's process ends when the file is written. The
other editors attached to a hosting editor lose their link at once. They
do not wait for its save. If the disk is slow, the terminal says `reovim:
still saving "NAME"`. If the save never ends, because the disk hangs, the
process stays and no signal but SIGKILL ends it.

If you leave while a save has failed, the terminal gets one line for its
file, such as `reovim: not written: "NAME": E212: ...`, and the exit code
is 1. It is so after `:q!`, `ZQ`, `:qa!`, `:cq`, SIGTERM and SIGHUP, and also
when the row has shown the failure before. So Git, or a script that started
the editor, learns that the file was not written. A later save of the same
file that lands takes the failure back. A write that is only refused, such
as E505, W12 or one without a name, is no failed save: `:q!` then leaves
with 0, as in Neovim.

For an editor on a server, Ctrl-C or SIGTERM ends this wait too. If the save
still runs, the line says `still saving "NAME"`. If the link ends first, by
SIGTERM during a save for example, it says `not known whether "NAME" was
written`. Both exit with 1. The files of a `:wa` that it had not come to yet
are named too, as `not written: "NAME"`. A server that ends leaves the line
`link gone, changes that were not saved are lost`, after those for the saves
if any.

A remote editor goes on with keys and edits while its server does not answer,
for example when the server has been stopped. A command such as `:w` waits up
to two seconds for the answer. Then it is refused and says so, and what was
typed behind a save is dropped, a quit too, so the editor stays. After two
seconds without a key the last row says `The server does not answer. Ctrl-C
twice leaves.` If the server answers again, the row goes and each edit made
meanwhile is sent, in order. Once the row has been there, two Ctrl-C in a row
leave with code 1. The first one is a key like any other. SIGTERM, SIGHUP and
SIGINT sent from outside leave at any time. The server keeps every finished
change that it was sent, while it lives. Text not ended with Esc and what was
typed during the silence are lost.

If the server answers but is so slow that the keys wait five seconds for an
undo, the row says `The server is slow. Ctrl-C twice leaves.` until they run.

If the server got the start of a save and then says nothing, the row says
`not known whether "NAME" was written: the server does not answer yet`. The
save is followed. When the answer comes, the text is marked saved, or the row
says why not. Until then another save is refused with `The last save is still
finishing`, and `:q!` leaves.

An editor that is only starting reads no key until the server answers. The
keys typed meanwhile then run once, in order. The row and Ctrl-C are the same.

If the link itself breaks, the editor comes back to its server and nothing
is lost. The server can take a moment to hear that the old link ended. Until
then the editor asks again, for ten seconds at most, and the last row says
`Reconnecting to the server. Ctrl-C twice leaves.` Where the keys still work,
it says `reconnecting; local edits kept` first, for two seconds after a key. If
the server does not take it back in that time, the editor ends as above.

`reovim cli` and `reovim view` have no name by which the server could know
them again. They ask for nothing twice and leave with code 1 when the link
breaks: `link gone`. If a line of `cli` was running, the message says that
its answer is lost and that the command may have taken effect. Look at the
result before you run it again.

A command can also ask for the state of another editor on the server, such
as `:cat /session/2/client/2/self/vim/mode`. If that editor has stopped, the
row says `Waiting for another editor. Ctrl-C twice leaves.` The keys work as
above. The wait ends after two seconds with `Busy`, and until that editor
answers again, the next such question is refused at once.

An editor that is its own server has no such way out. If its disk hangs, or
it asks an attached editor that has stopped, it reads no key until the
answer comes, because leaving would end the server for every editor
attached to it.

When the hosting editor exits by force, it skips asking attached editors
about their writes. Their unsealed copies are dropped on disconnect.
Ordinary quits wait for attached editors.

## Installation and cleanup

Quitting waits for the server to finish installing a sealed copy, even if
the editor that sent it has disconnected. A power failure or killing the
server with `kill -9` during a write in place can leave a mix of old and
new text. Look beside the file for the complete copy named
`NAME.PID.NUMBER~`. PID is the server's process number. Each stage gets
a new number. The editor skips occupied names and the destination itself.
Only the NAME part of a temporary may be shortened, at a UTF-8 boundary,
to keep the name within 255 bytes.

A kill between the swap of the names and the end of the save leaves the
file that was there under such a name, and your text in the file itself.
That is the older file, or the newer one of a program that saved at that
moment: compare the two before you remove one. Both are always whole, and
nobody removes that copy but you.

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
