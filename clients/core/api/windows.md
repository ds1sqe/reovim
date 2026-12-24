# Windows, tabs and floating regions

Status: Experimental [contracts](src/windows.rs).

## Subjects and ownership

A window is a Client-owned region Resource over a Buffer rd, never another
Buffer. Its Plugin produces a grid View or a canvas display source. A tab is
an ordered Resource containing a tiled layout, [tool windows](places.md)
and floating windows. A layout leaf names a window; a branch has two children.
Identity is Rd; a tabline position or child name is not identity.

Core owns the logical split tree, fractions, focus/recent/zoom and identities.
TUI owns cell allocation, minima, directional neighbours, hit-testing and
painting through a composition-bound geometry provider. Plugins express semantic
intent, never compute screen rectangles. Kernel sees Resources and declared
operations, never text positions, tabs, viewports or input policy.

Vim state ownership:
- Window: cursor, top, desired column, local viewport options, remembered
  per-Buffer view, alternate Buffer, jumplist, closed folds and Visual state.
- Buffer: text, History, local marks, changelist and last Visual marks.
- Session: registers, macros, keymap, search/find/dot-repeat and defaults.

One modal input transaction moves between focus contexts; focus changes end
pending operators and Visual mode. Undo restores the invoking window cursor.

The [keyboard consumer companion](src/lib.rs) separates prefetch from
acknowledgement; keyboard v1 stays unchanged. Core routes unacknowledged
presses at focus changes. Only the active region's primary subscription
controls that boundary; key, clock and source are not admission identity.

Composition binds View, Size, regions::Context, view_options and rows facts.
Window/Buffer options resolve against session defaults. Contexts share one
Buffer watch. Window/tab close preserves Buffer text and History.

## Committed presentation facts

`windows.facts(window)` uses committed View and pre-decoration folded source
geometry, never live Vim: folds, then collected conceal, then Virtual items.
Its <=64 whole-line segments are a superset; Virtual items may push some out.
Only HIDDEN runs refresh source geometry; this is not pointer geometry.
Core supplies focus; cursor/top are bytes, line is zero-based, generation
identifies Buffer content. Missing snapshots return Busy; changed View/options/folds/
source are Stale; too many segments is NoSpace.
When windows.facts returns Busy/Stale, looks.runs providers return empty
unsettled runs: geometry can collect runs before facts commit.

## Manager and layout

Windows v7 at `/self/dev/windows` enumerates windows. READ layout() gives
neighbours, split room and possible weight changes without applying them.
Each window offers window v2 and ask/size/view/current/context/layout/keyboard
cells. Window.layout gives rows. Region::of uses attachment. Region::at takes a window.
Current reports focus/layout. View/context/over are Rds or NONE; over names the
Buffer. Kind 0 is grid, 1 canvas with Canvas.current as source.
`windows.destination(window)` reads the file target. NONE uses current focus.
A tool targets its origin or the first surviving tile. Other windows target
themselves. Reading preserves focus. `Window.retain` reports `Place.retain`
for [tool row reuse](places.md). Closing a parked tab's tool preserves focus.

`/self/dev/tabs` offers tabs v1 and enumerates stable tab Resources in tabline
order. Create appends and selects; selection restores the saved focused window.
Move uses a zero-based final index clamped to the last position. Only retains
one tab after checking every retiring context, with no partial refusal.
Tab.root names the tiled tree, focused the active window, zoomed the temporary
zoom target or NONE. Floats belong to a tab but are outside its tiled root.

`windows.node(rd)` reads a tree node. Axis 0 is a leaf: window is live and
first/second are NONE, share/total zero. Axis 1 divides columns; axis 2 rows.
Branches have window NONE, distinct live children, and 0 < share < total;
share/total is the first child's requested fraction. Trees are acyclic and
each tiled window appears exactly once. TUI resolves fractions and minima
into actual cells. Resources retire with Gone, and are never reused within
the Client lifetime. `windows.share` revalidates a current-tab split and revision, then installs
one strict-interior share/total, preserving descendants. TUI supplies cell
geometry/minima; total can change for one-cell resolution after resize.
Every layout/focus mutation advances the Client-wide revision and emits
Modify on affected window/tab/manager facts. Enumeration changes emit
Create/Gone. READs are coherent; compare windows.current revisions around traversals.

Split copies the source window's local view/options into a new context; its
Buffer remains shared. NONE Ask.target inherits that Buffer and Plugin;
otherwise the existing open Ask rules apply. Size zero uses default split
balancing; a positive size requests the new pane's extent on the split axis.
Geometry returns prospective split fractions before any attachment. Core
validates all pages, prepares the real child identities, then installs the split
tree and fractions together. Show changes only one window's binding. Focus with
an empty direction names a window; directional requests are resolved by TUI
geometry. Swap exchanges neighbouring tiles, preserving focus and weights; at an
edge it does nothing. Previous means previous in traversal order; last means the
final leaf. Recent selects the last accessed window in that tab (`<C-w>p`);
previous selects the traversal predecessor (`<C-w>W`). Traversal follows tree
order. Recent falls back to current if its target retired; selecting current
leaves recent unchanged. Resize requests signed cell deltas; minima/neighbor
choice are TUI policy. Fit with axis and size zero maximizes both dimensions
together. Equalize asks geometry for equal leaf sizes, including separators and
cell remainders. Zoom changes visible allocation while preserving tree/weights;
focusing another window or closing its target clears zoom. Tile inserts a float
beside the focused tiled window using the default split policy.

Invalid axis/direction, cross-tab references, source ownership or sizes are
Invalid before mutation; removed handles are Gone. Busy means a valid request
cannot fit, focus is captured, or closing would remove the final tab. Closing
a tab's final window closes that tab when another tab remains. Plugin/open errors leave the old binding/layout/focus
intact. Tab close releases its owned windows atomically; Buffer close/refusal
and last-window quit remain explicit caller policy. Never silently discard.

## Composition and geometry

`window_owner` v2 on a Plugin's `windows` resource is composition-only.
Attach prepares a View for the explicit window, optionally copying an origin.
Activate hands over the single modal transaction. Detach retires that context.
Check_detach is composition-only READ and performs no mutation. After
successful checks, detach introduces no new refusal until a checked context
changes; Core's change guard keeps it so. Group close preflights every target
before changing layout or retiring any context, failing as a whole unchanged.
`first` starts a group, and each answer is for closing the window with all
those asked for since: together they may be the last ones on a text.
Show prepares a replacement from that window's Ask, returning its new View;
preparation failure preserves the old View, input handoff and Ask. Its parent
publishes the existing context facts and a READ `over` cell containing the
Buffer Rd. A READ `snapshot` sibling gives a fresh passive `window::View`
without processing input, changing modal state or consuming queued keys.
Geometry projects its cursor through the same rows/options used to paint;
last-completed window.current remains the fallback for legacy Plugins.
Root Plugin facts alias the active context. Vim dispatches via `/self/vim/bin`.
A lookup under `/self/vim/windows/<context>/bin` creates names through the
requested command in declaration order. Listing creates the remaining names.
A bin watch observes their Create events. Closing the context retires them.
A legacy Plugin refuses a second attachment before its state changes.

Composition alone binds `windows.geometry` once. The READ geometry provider
resolves a revisioned tree and editing-area bounds into rectangles, neighbours,
hits and requested weight changes. Allocate returns pages of at most 256
rectangles; continuation is the returned `next` window Rd, NONE at the end.
This transport bound is not a cap on windows. Core validates returned weights
before changing its tree. Resize/fit return paged Weights with the same
256-item transport bound; after NONE starts, after=next continues, NONE ends.
Next names the last returned branch. Core gathers every page before validating
and committing any fractions, so a later-page failure leaves the tree intact.
Split checks capacity before attaching. Geometry fit on axis 0 with size 0
requests the [focus layout](view-options.md#focus). On axes 1 and 2, size 0
requests the maximum. Only retires sibling tiles and their dependent floats
as one manager operation; targeting a float is Invalid. Geometry never
owns the logical tree or mutates Plugin state. Plugins cannot bind geometry
or call the owner companion; Host enforces this for local and remote calls.

## Focus and input

The Client records keyboard input once before dispatch. Focus selects one
window's Plugin context; temporary minibuffer/picker focus retains the
originating window identity under regions v3. NONE restores that origin.
A closed origin restores a live focusable window in its tab, or the active
tab if that tab closed. Restoring focus never resurrects a retired Resource.
Focus changes neither reopen a Plugin nor duplicate session state. A pending
save retains its input transaction; focus/rebind/detach of its context returns
Busy until completion, as input remains queued behind the write. Queued
inputs retain ordering across binding/open transitions and are delivered
once to their arrival context. Stream observers have independent cursors.

Pointer v1 is an ordered stream of whole Events, not a mutation API. Client
stamps time/source and an increasing sequence. A read too small for a whole
record is Invalid without advancing; empty means caught up. Bounded retention
may evict old records; seq exposes the gap. Pointer targets are independent
of keyboard focus. TUI hit-tests topmost eligible windows; a pointer-ineligible
float passes through. A drag retains its captured target until release or
Gone; after Gone it cancels, never retargets. Unknown action/button/modifier
bits are Invalid. Actions 0/1/2/3/4 are move/press/release/wheel/seek.
Move/release may have button zero; wheel and seek require zero.
Only wheel carries deltas/momentum; other events carry zero/false there.

Seek row is a nonnegative logical source row, col zero, with live window and
mapping. TUI emits it during scrollbar press/drag; Plugins call pointer_rows.seek
and apply Position; Stale drops without fallback. Other coordinates are signed
region-local cells. TUI owns separators and scrollbar hit zones, not text hits.
The companion pointer_rows v4 is on the same row provider as rows v1:
hit/scroll/seek return Position; the Plugin applies it and owns selections.
Stamp fences Buffer/revision/projection; mismatch is Stale. Old clicks never
use new mappings. Gutters map to line starts, inline virtual cells to anchors;
Eol/whole virtual rows and outside hits are Invalid.
The painted projection also owns motion, scrolloff and paging height. Tops
address source blocks; Above rows precede the top line, excess clipped above.
No top inside a virtual block; motion skips/clamps targets in its direction.
Fold(Hit) resolves a displayed fold-column +/- cell to its exact Closed
candidate, Unsupported elsewhere, with the same fences. Only its owner toggles.
Scroll takes display rows and seek takes bounded logical rows. Wheel dx and zl/zh/zs/ze pan (WRITE) the stamped nowrap layout and return
the source cursor to apply. Painted reads last-drawn logical row metrics.
A View with an unchanged top does not say whether it was scrolled there again,
so after a scroll the owner calls settle with its top. The next frame starts
there, and the Room it answers is where the cursor does not move that top.

## Floating and canvas regions

Floating moves a window from its tiled tree to its tab's floating collection;
it cannot remove the final tiled window. Anchor NONE means tab editing area;
otherwise a live same-tab window. At 0 anchors to its region, 1 its semantic
cursor (requires a grid source); corners are NW/NE/SW/SE. Cyclic/self anchors
are Invalid. Width/height are positive requested cells; Client clips to the
available area. Signed offsets are relative to the anchor, never absolute
screen placement. Higher z paints/hit-tests last; ties use Resource creation
order. Focusable and mouse are independent; explicit keyboard focus on a
nonfocusable float is Invalid. Reconfiguring one to nonfocusable restores
editing focus. Anchor removal closes dependent floats and restores focus.
Tab switches hide its floats. Placement is a READ snapshot of revision and
Float request; tiled targets are Invalid. No native external windows are needed.

Each window's `decoration` offers window_looks v1: border is empty or eight
single-cell, non-control glyphs clockwise from NW; title requires a border, and
its controls are shown as `^[`. Look is resolved style bits. Configure requires
a float and validates before mutation. Accepted configure emits Modify on
decoration and window; only changing border presence advances the layout
revision. Title is left aligned and clipped inside the upper border. Float
sizes describe content; a border occupies outer cells and disappears when fewer
than three rows or columns fit. Tiling stops painting decoration. TUI clips
floats to the screen and paints them over chrome in z order. Geometry v2 uses
editing-area cells.

Picker and which-key keep [regions v3](chrome.md#region-attachment), input and
deadlines. Each attachment owns a real float, exposed by a READ encoded-Rd
`window` child (NONE for other roles). View.over NONE hides it; reopening
in another tab rebinds its float. Their bottom placement preserves the
tabline and an editing row. Only the picker has a nine-row limit.
Picker's temporary focus retains the originating editing window identity.
Attachment-owned floats reject tile and focusable=true as Invalid before
mutation; their keyboard input belongs to regions v3.
Unload retires both attachment and float; a surviving attachment recreates its
float if its previous tab was closed.

Canvas v1 binds a READ Plugin-owned source carrying existing display::Screen
bytes: rows of text with resolved look runs, clipped to the allocated region.
Its source offers display v1; source/binding changes emit Modify. Bind
validates declaration, rights, ownership and decoding before replacement. Display's text/run/cursor rules and bounds apply, including
UTF-8 byte run positions. TUI projects these rows into cells; region Size is
still the allocation authority. Canvas is not a Buffer clone or text editor;
its owner interprets input. NONE or source removal restores the grid source.

## Scrollbar and kinetic policy

The Client-owned bool cell `/self/dev/display/0/options/scrollbar` defaults
to `1`. It reserves the rightmost column of each editing window even when the
track is hidden; one-column windows retain their editing cell. `:set`
scrollbar/noscrollbar/query/reset use this same global cell. Reference parity
disables it for nvim's geometry; no window-local override is defined.
Pointer_rows.metrics gives coherent logical-source-row top/visible/total and
Stamp for that window. Empty text has one source row; wrapped/virtual rows
never inflate total. Visible counts distinct source rows intersecting the
viewport; top is its first source row. TUI derives track/handle from these
metrics and allocation; search/diagnostic marks remain separate producers.
Dragging requests seek, whose returned top/cursor is applied by the owner.

Scrolling v1 at `/self/dev/scrolling` holds a Client setting, kinetic=false
by default. Explicit user configuration may enable it. Host-provided momentum
bypasses kinetic generation; any key cancels animation. Wheel intent coalesces
per frame without changing recorded event order. No Buffer, History or Vim
option mutation, hardcoded physics curve, or latency qualification is implied.
