# Tool windows

A place is a layout property of a [window](windows.md).
`windows.place(origin, ask, place, content_lines, retain)` opens a tool in the
origin's tab and returns its window Rd. NONE selects the focused origin.
The Plugin supplies its ordinary open request, a title in `ask.name`
and the number of content lines. Inspect exposes the requested place,
title, line count and retention flag. An ordinary file window has an empty
place. A tool that sets `retain` permits reuse of its rendered rows while
unfocused. Its owner must signal private changes through `windows.refresh`
or a Modify event on its window. Changes to the panel rectangle (position
or size), draft, presentation providers, view options or theme invalidate
its rows independently.

| Place | Allocation |
|---|---|
| side | The left 40 columns of the editing area above any bottom tool. |
| bottom | The width of the editing area. The title and content together occupy at most one third of the screen height. |
| float | Centred, four fifths of each screen dimension rounded down. |

Each allocation includes a title row. Side and bottom permit one window
each per tab. A duplicate returns Busy before creating a window. Below 60
columns a focused side becomes modal. Shrinking past this width closes
each side that lacks focus in its own tab. Narrow floats leave the command
row visible. Below 100 columns the Client hides a float's attached
preview. Resize recomputes the allocation, including pointer targets.
The roles `panel.background` and `panel.title` paint the contents and title.
The frontmost modal floats over a layer painted with `dim`.

Vim opens a multiline listing in `bottom` by default. Set `output=float`
to open it in a float. The title names the command that produced it.
In Normal mode, `q` and Escape dismiss the listing. An options preview
restores its still-current writes on dismissal. Enter accepts the preview.

Opening focuses the tool. Directional motion and cycling can enter and
leave docked tools. The frontmost modal contains keyboard and pointer input.
If Vim must finish a command or write first, each frame retries focus.
Closing a focused tool selects its live origin or a surviving file window.
Closing an unfocused tool preserves the active window. A file retains its
own buffer, cursor and scroll while a tool is open. Opening another buffer
from a tool focuses its file origin, or the first file tile if the origin
has closed. A float closes, including a side tool displayed as a modal float.
A dock keeps its buffer and title. Vim checks the destination before leaving
its buffer. A refusal keeps the tool focused and displays the error there.

Vim's ordinary window-close commands dismiss a tool. In a listing,
`ZZ`, `:x` and `:wq` dismiss it without writing. Deleting the current
listing buffer also dismisses its window. Split, only, equalize, fit, resize,
swap and zoom operate on file tiles and are refused when issued from a tool.
Retiring a tab retires its tools. Low-level floats and chrome attachments
retain their placement and input contracts in windows.md.

Vim opens a directory as a read-only listing. At startup its file window
holds an empty buffer. Opening a directory from a file keeps that file in
its window. The first frame shows the default side listing before startup
commands run. The init runs in the file window. At the end of startup the
listing reopens at its saved row in the selected form. If the init changes
the current window, that window keeps focus. Dismissing a window-form
listing returns to the file or tool the init opened there. The explorer
uses the side place by default. The session option `explorer=float` selects
a modal listing. With `explorer=window` the listing replaces the file view
and uses the ordinary buffer leave guard. If that guard refuses the startup
listing, the command row shows its reason and the modified draft is kept.
The explorer provider owns entry order, resource identities, creation and
colours. Enter opens a file in the origin, or lists a directory in place.
`-` goes to the parent and `a` creates a child. Leader-e opens, focuses
or dismisses the tab's listing. Leader-y copies the selected entry paths.

A Plugin may submit a raw command through `command_line.submit(window,
text)` on `/self/dev/windows`. The focused window's declared owner accepts
one line for its next input boundary and publishes feedback on its own row.
A closed window reports Gone, another focused window reports Stale, an
occupied slot reports Busy and an owner without a provider reports
Unsupported. WRITE on the windows manager gates submission. The editor
runs the line with the user's authority in that window.
