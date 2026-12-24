# 02 — Client

A Client is a Driver on the far side of the wire. It uses the tree with
the same ops a Module uses, and it may serve rds with the same seven
slots. One protocol, both directions.

## Connect

`connect(credential, session?)`. The Kernel attaches to the named
Session or makes one, makes `/session/<id>/client/<cid>`, and answers
`(session id, cid)`. Ids 0 and 1 are known; everything else is `lookup`.

`load <path>` and `unload <name>` are commands on this layer.

## Capability

The Client registers what it wants to expose under its own Container:

```text
/session/<id>/client/<cid>/
  capability     Read rd; bytes the Client's Plugins understand
  role           Read rd; what the Client is: `tui`, `cli` or `log`
  display        optional; present if a Module may push frames
```

The Kernel stores and serves these bytes. It never parses them.

## Input

Raw keys never cross the wire. A Plugin turns keys into `call`s. A
Module sees calls, never keys. Plugin state, rendering and input
resolution live in the Client; the capability a Plugin reads is its own
Client's, read locally.

## Resolver

A resolver turns input into editing decisions: mode, counts, pending
operators, bindings and continuation state are its own. The Client
hosts it, and five declared records (the `resolver` api in
clients/core/api) are what crosses between them. None of them is the
text.

- It takes an `Input`: one `Press`, the `origin` saying whose key it
  is — the user's, a macro's, a `.`'s — and `released` saying whether
  a failed prefix let that key go.
- It hands back `Fed`, which is keys and not an outcome: a macro's
  run, or the keys `.` answered. The host pushes them onto its own
  queue as `Input`s, so a resolver feeds itself nothing.
- It answers its host's outcomes, of which one is declared: a
  `Command`, a line for the shell to run whole.
- It receives a `Reply`: the clipboard's text for a put that waits on
  it, or the operation that was refused and the `error` that stopped
  it, under the continuation the wait was made with.
- It exposes a `State`: the `mode`, the `showcmd` a count and a
  pending operator spell (`3d`), and `waiting`, the continuation
  still unanswered. A frame reads it once.

A `Command`'s line is `NAME [--bang] [--address ADDR] REST`. Vim's
own grammar is read off the front of a `:` line and put back on as
flags, so `:5,10s/a/b/` is `s --address 5,10 /a/b/`, and a line whose
name is none of Vim's is itself: `:ls /module | cat`. The host runs
it whole through the shell and holds no parser. Names resolve on
PATH, where Vim's Ex names and every abbreviation nvim takes stand
first as rds under `/self/vim/bin`, each offering the declaration its
own shape needs; a name that reads an address takes it as text and
resolves it through the engine's one resolver, so a range is read in
one place and the shell learns no line number.

A mode is the Client's. Normal, Insert, Replace, Command, Window and the
visual ones are numbers in `State.mode`, which the api's own `mode` module
names, read by the Client that draws the frame and by `/self/vim/mode`,
which spells the name back. `:` is the change to Command mode and
nothing more; the line typed after it is composed there. No mode
reaches the Kernel, a Module or a Driver.

The host performs the outcomes and owns what they reach: handles, the
input queue, the replay budget, the shell, and the tree a name
resolves over. It reads no field of the resolver. The search view is
its own too: one view per stay, opened over the draft at the first
search and sought at every key after through the search Module's
`seek`, so a growing line reads one view's `matches` and no key opens
a second.

What a resolver decides beyond a line for the shell is its own, in
its own types: Vim's edits, opens, jumps and searches are enums of
plugins/vim's that its host matches, and nothing is declared here for
a consumer that does not exist. A second resolver brings its own
declaration with it. The boundary is the crate split — the engine one
crate, its host another, `Vim` with no `pub` field, the readings it
offers the only doors — and a `compile_fail` doc test in the host
keeps it.

A `Press` is never invented. A key no person typed — a macro's, a
repeat's, one a prefix let go — carries the press of the key that made
it, so a recorded stream replays as it was and no clock and no source
is made up.

One numbering answers every wait, and it only grows. An outcome that
waits carries a continuation, a search's own epoch drawn from the same
counter, the reply carries it back, and a number that is not the one
waited for is stale and means nothing. The host echoes the number and
never reads what it stands for.

The keymap is the resolver's data: keys as a person types them and the
line they run. Which binding a prefix may still become, and letting
those keys go again when none does, is the resolver's; the host runs
what it is handed back. Nothing of a keymap crosses the wire, and a
Plugin that needs no modes is given no mode system.

## Chrome

The Experimental [chrome contracts](../../clients/core/api/chrome.md)
declare per-window context, Plugin regions, minibuffer handover and
message streams. Plugins own presentation policy, the host owns focus
and input dispatch, and the tui owns layout and painting. Declarations
alone do not establish runtime providers. Further declarations cover
[picker/keymap](../../clients/core/api/picker.md),
[view options/rows](../../clients/core/api/view-options.md) and
[theme data](../../clients/core/api/theme.md) and
[windows/tabs/pointer/canvas](../../clients/core/api/windows.md).

## Wire

Client as user: `lookup`, `info`, `parent`, `children`, `open`, `read`,
`write`, `call`, `watch`, `since`, `unwatch`, `close`, `ask`, `cancel`.

Client as Driver: the seven slots down; up, only `done` and
`changed`. A Client's own Modules register under its `self`, and the
Kernel mirrors those rows as somebody asks for them, so no
`register`, `name`, `report` or `unregister` crosses. The mirror is
for everybody else: a Client that meets its own `client/<cid>/self`,
by that path or as a child of its own client rd, answers on its own
root and sends nothing, an op forwarded back to its sender being one
that waits on the thread that sent it. `changed`
carries four kinds where a Module's carries two: `Modify` and
`Attrib` are events; `Gone` retires the mirrored row with its
subtree; `Create` unmarks its listing, so the next `children` asks
the Client again.

Mirrored APIs use declarations read asynchronously from the serving Client's
`/sys/decls/<hash>`, verified against their canonical identity and installed by
the ordinary [report and call authority](00-core.md). Received
Attrib withdraws old APIs until refreshed metadata is installed; a failed
refresh leaves them withdrawn.
Only declared Rd fields cross identity spaces: nested fields are translated,
new returned resources are mirrored under their actual parents, and shared
server IDs remain shared. Parent walks refuse cycles and more than 64 levels.
The shared absent-resource sentinel is preserved without a resource walk.
Opaque integers and bytes are never interpreted as resource identities.
A forwarded call stays Pending until the Client sends Done; an unanswered
Ask returns Pending with the same token. Client serving remains at depth zero.
An op that only reads the Client's tree ends as Busy when it is asked after two
seconds without an answer: the later answer is dropped and the op is not sent
again. Any other op waits for as long as the Client takes.
This does not introduce local Driver Pending support or make synchronous VM
execution cooperative.

Every call carries the per-connection sequence from Reply. On reconnect
the Client presents the credential, repeats unanswered sequences, and
resumes each watch with `since(cursor)`. Until then its client rd stays, with
no `self` under it. A Client that quits says that its `self` is gone, and is
forgotten with its link.

The Rust Client's owned requests retain their original sequence and Pending
token across turns. Sending and trying a reply never wait for the remote end;
explicit blocking helpers remain available outside a frame scope. Admission
and retained completions are bounded. Cancellation proves withdrawal only
before transport admission. After admission its receipt stays uncertain until
the domain owner supplies readback; cancellation promises no rollback.

An attached editor does not wait long for its Server. It asks for events in
the background, and while nothing at all has come back for 60 ms every other
ask answers `Busy` at once. One that is on its way then is given up, and an
edit or a log line goes on without its answer. `Busy` says that the ask may be
made again. A call that changes something may be done at the Server, so it
answers `Cancelled` and is not sent twice: asked again on its handle it gets the
answer to the first. Keys and frames go on with what is known: the draft, names
found before, the decorations drawn last. Edits, log lines and closed handles
are kept and sent when the Server speaks again; the Client then gets one
`Overflow`, so what was drawn without is read and drawn again. A save says that its file is not written and that the Server does not
answer, and the editor stays. Where the Server got the save and did not answer,
it says that this is not known yet. The save goes on when the word comes, and
its end is told then.

A command that a person asked for, such as `:w`, `:e` or a picker's choice,
waits up to two seconds for the Server before it is refused and has to be typed
again. Ctrl-C ends that wait, and drops what was typed before it. A forced quit
and a command that is all done in the editor do not wait. `:q` waits until the
Server tells whether text of another Client would go with this one.

Each edit of a silent time goes to the Server by itself and is one step of
undo. Up to 256 of them wait, fewer behind a very long history; what is typed
after that becomes one more. What the Server writes anew for one edit of a
view, as the text column of a Hex view, is put under the edits made since.
