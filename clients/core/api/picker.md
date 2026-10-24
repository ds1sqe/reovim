# Picker and keymap contracts

Status: Experimental declarations. Picker and which-key providers are not
installed by these declarations. Fipe production registration arrives with
each provider; the committed modules are parser/import tested now. The currently implemented attachment/focus
behavior is in [chrome](chrome.md). Wire shapes are in
[chrome.rs](src/chrome.rs); existing execution metadata is in
[lib.rs](src/lib.rs). Kernel, window and display records are unchanged.

## Terms and ownership

A candidate has a stable opaque id, display text and documentation. A source
is an immediate child listing or an owner's normalized method-output
snapshot. The owner retains the operation and the association between an
id and its original value. The picker owns query editing, matching and
selection. The Client owns focus and the drawer owns geometry.

The declared `picker` role is focusable; `whichkey` is passive. They add to
the four roles in chrome.md when their providers land. Picker uses
`sh::Line`, with its own query, rather than replacing the existing
minibuffer's owner or adding selection keys to every prompt callback.
Context.keymap and Context.options are optional source Rds; NONE means no
supporting provider. They are not copied keymap/option values. The extended
Context is part of regions version 2; all consumers rebuild together.

## Sources and session

`/self/picker/open` offers `picker` WRITE methods:

- children(Open { owner, source, prompt }): snapshot immediate children in
  listing order, with id = child Rd.0 and Info supplying text.
- items(Items { owner, prompt, items }): normalized Item { id, text, doc }
  snapshot from any declared method's Sequence output. The owner invokes
  that method with its actual rights/input and validates its type first.

Items also accepts normalized owned output cells such as exec.metadata.
The owner closes those cells after decoding. Picker never accepts arbitrary
method names, interprets a doc as code, or reruns a source per character.
Recursive file traversal belongs to the file source owner using existing
children/info operations. Buffer sources use chrome.md's eligibility rule.
Children sources watch membership/names/removal; Overflow rebuilds the
snapshot. The owner revalidates a chosen identity before opening it.
Identical labels may have different ids; duplicate ids are Invalid.

Bounds: 16,384 entries, 16 MiB total encoded candidate data, 1024 UTF-8
bytes per label, 4096 per doc, prompt 64, query 256. Reject excess with
NoSpace before opening/changing a session; never silently truncate.
Owners preflight normalized snapshots against these limits. Malformed
values outside declared wire types are Invalid before a provider call.
Bounded work does not prove the 16 ms input-to-frame budget. A 10k-entry
source must be measured with the implementation and raw samples retained.

Validate owner/source before focus. A second session is Busy. The owner
offers `pick_owner.choose(id)` and cancel(), both WRITE. Enter chooses;
Esc cancels; Up/Down or C-p/C-n changes selection. The Plugin requests at
most eight candidate rows plus one query row; the drawer clips, preserving
an editing row and the focused query before passive bars at tiny heights.
Preview is outside this contract.

Callbacks run once after input routing through the host's existing queue.
Release mutable state before crossing Drivers. Owner/source removal cancels,
closes watches and returns focus to the originating editing window. Failed
callbacks preserve their error through the ordinary messages path.

## Matching

Picker uses a greedy leftmost scalar subsequence, ASCII case-insensitive,
with non-ASCII scalars matching exactly. There is no normalization or locale dependency.
Skipped scalars are between the first and last match, excluding matches.
Rank by fewer skipped scalars, earlier match start, shorter label, then
original source order. An empty query retains source order. Cache source
labels outside query endpoints and draw only the visible candidate rows.

## Keymap and which-key

The existing keymap resource keeps its READ replay-script bytes and adds
`keymap.current() -> Hints` READ. The resolver filters its actual held keys
using the same Leader expansion and ordering as ordinary binding lookup.
Hints { prefix, since, bindings } carries display text, Host monotonic
nanoseconds and Binding { keys, line, doc } entries. Prefix is never input
identity and may visibly truncate at 4096 UTF-8 bytes. No held prefix means
empty hints and since=0. Modify announces prefix/binding/Leader changes.

Keys retain their original notation (64 bytes); line is at most 4096 and
doc at most 256. The map keeps at most 4096 bindings and 4 MiB encoded data;
overflow preserves the previous map. Docs are the optional third argument
to the existing bind command, default empty; two-argument syntax remains.
Its Experimental command declaration changes version when providers and
direct callers migrate together. There is no second bind method. Empty doc
uses the simple command's metadata first line, then the bound line.

Which-key reads Context.keymap through this declaration, never parses the
replay script or names a concrete editing Plugin. It shows continuations
after 500 ms of the current held prefix, using the Host clock in chrome.md.
A changed prefix restarts the delay; clear/owner loss hides immediately.
This is presentation only: no automatic binding execution or held-key
release. Exact-with-longer, replay, origin and macro semantics stay owned
by the resolver.

Its View declares `whichkey.deadline() -> u64` READ, 0 meaning none. The
drawer caches it, shortens its normal poll wait and reads the View when
due; real Modify events independently refresh state. Only this declared
READ api is forwarded for the role. No periodic Plugin tick/source polling.

## Commands and explorer

M-x uses exec.metadata for the originating command surface, including its
Vim/static/exported declarations, cwd/PATH/import scope. Map name/doc/form
to candidates and retain ids locally. Required-argument commands open the
existing minibuffer with name plus a space; no-argument commands enqueue
the name through the normal Command path. Ex abbreviations remain Vim's
policy. The default M-x changes from cli to picker when implemented; cli
remains an explicit command. No new command discovery service is needed.

Explorer `a` asks the shared minibuffer for one name. Submit calls the
current directory's declared fs.create under WRITE; a trailing slash uses
fs.mkdir after removing it. Empty input cancels. Internal slash, dot,
dotdot and NUL are Invalid; existing names are Stale; missing rights remain
Denied. Never fall back to overwrite. Success selects/refills using the
returned Rd and events; Enter retains the existing ask path. No new fs API
or native I/O in the Plugin is needed.

## Evidence boundary

Declaration/type/render tests prove record transport and method rights.
Runtime implementations must exercise focus, removal, callback failures,
source gaps/limits, repeated labels, prefix timing and the 10k-entry input
budget through public providers. See [view options](view-options.md) and
[theme data](theme.md) for the remaining presentation contracts.
