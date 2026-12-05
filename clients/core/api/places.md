# Tool windows

A place is a layout property of a [window](windows.md).
`windows.place(origin, ask, place, content_lines)` opens a tool in the
origin's tab and returns its window Rd. NONE selects the focused origin.
The Plugin supplies its ordinary open request, a title in `ask.name`
and the number of content lines. Inspect exposes the requested place,
title and line count. An ordinary file window has an empty place.

| Place | Allocation |
|---|---|
| side | The left 40 columns of the editing area above any bottom tool. |
| bottom | The width of the editing area. The title and content together occupy at most one third of the screen height. |
| float | Centred, four fifths of each screen dimension rounded down. |

Each allocation includes a title row. Side and bottom permit one window
each per tab. A duplicate returns Busy before creating a window. Below 60
columns side becomes a modal float and floats fill the screen. Below 100
columns the Client hides a float's attached preview. Resize recomputes the
allocation, including pointer targets. The roles `panel.background` and
`panel.title` paint the contents and title. The frontmost modal floats over
a layer painted with `dim`.

Vim opens a multiline listing in `bottom` by default. Set `output=float`
to open it in a float. The title names the command that produced it.
In Normal mode, `q` and Escape dismiss the listing. An options preview
restores its still-current writes on dismissal. Enter accepts the preview.

Opening focuses the tool. Directional motion and cycling can enter and
leave docked tools. The frontmost modal contains keyboard and pointer input.
Closing a focused tool selects its live origin or a surviving file window.
Closing an unfocused tool preserves the active window. A file retains its
own buffer, cursor and scroll while a tool is open.

File splits, close, only, equalize, fit, resize, swap and zoom operate on
the file tree. Vim refuses structural window commands issued from a tool.
Dismiss through the tool's own command or close its window explicitly.
Retiring a tab retires its tools. Low-level floats and chrome attachments
retain their placement and input contracts in windows.md.
