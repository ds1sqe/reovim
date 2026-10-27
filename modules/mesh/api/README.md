# Mesh parsed view

Experimental declarations: [src/lib.rs](src/lib.rs). Mesh is a portable,
Client-hosted derived Module at `/self/mesh`, serving geometry over the
same live draft the text Plugin edits. A draft's generation includes
pending unsaved changes; it is independent of server History. Mesh never
syncs, edits, saves or owns a second History.

`mesh_open/1.open(source) -> Rd` requires WRITE on `/self/mesh/open`.
The source must be readable and offer Client draft/2 with a nonzero
generation (zero denotes no accepted geometry). Each call creates
an independent root with `source` and `parsed` READ children. Composition
opens once and shares that root between picture and render consumers.
First root READ acquisition opens/watches the draft before observing it.
Child readers require a live root lease and do not extend it. Last root
close retires the root/children and source/job observers. It leaves the
editable source intact. Gone retires the view; Overflow invalidates work.

`pump(view)` on that entry requires WRITE and a live root READ lease. One
turn observes the draft generation and advances one bounded capture or
nonblocking job poll/admission. It never parses inline or waits. Reads of
the parsed cell only return cached bytes; no capture, parse or poll occurs
in a display read. Capture reads at most 64 KiB per turn and is fenced by
draft identity/generation. Stale work is discarded before publication.

The `mesh/1` record-only declaration identifies `parsed`. One read at
zero with 65,536 bytes returns one complete encoded Snapshot; an
undersized request is Invalid. Any positive offset returns EOF. This
complete-record rule prevents a generic sequential reader from appending
a tail from another publication. Snapshot always fits within 64 KiB.
Successful replacement emits Modify on parsed and root. Source is the
draft identity. Observed is its latest observed generation; accepted is
the generation of retained geometry, zero when none has been accepted.
Pending is true while the latest input needs capture/parse. Valid is true
only after successful parsing of observed. Invalid input keeps accepted
geometry with valid=false and a bounded line/error; line zero means no
source line applies. Pending input clears earlier errors. Empty valid
input has empty geometry and valid=true; it is not a parse failure.

## Format

UTF-8 `.mesh` is an OBJ-like subset: blank lines, `#` comments, `v X Y Z`
and `f A B C`. ASCII whitespace and CRLF are accepted; comments may trail
a record. A vertex contains three finite f64 coordinates, each within
[-1e6, 1e6]. A face contains three positive decimal one-based indices into
vertices already declared. Parsed Face records convert them to zero-based
indices. Indices are generation-local, never persistent element identity.
Degenerate triangles are retained; renderers must handle zero area safely.
No groups, materials, UVs, normals, polygons, negative indices or full OBJ
compatibility is promised. Unknown or malformed records fail explicitly;
there is no partial acceptance.

Named limits: 1 MiB input, 1,024 vertices, 2,048 faces, 512 UTF-8 error
bytes and a 65,536-byte parsed record. Pressure reports NoSpace in the
parse status without replacing accepted geometry. Syntax/encoding/range
errors identify their line and reason. Kernel/transport failures retain
their cause; missing job support is visible Unsupported, never inline work.

## Owned work

`mesh.parse` consumes encoded mesh_open::Capture and returns encoded
mesh::Snapshot through existing client.jobs/client.job. Capture carries
owned bytes and provenance, no Calls, live draft or handle. The parser
runs off the frame owner. Its result names Capture's source/generation.
The owner validates the result and rechecks lifetime/generation before
installation. One active job and the latest pending capture are retained;
new edits coalesce. Closing an observer never joins or cancels already
admitted native work, which remains charged until completion. No stale
completion may replace newer state. Picture/render watch the parsed
record, not source text; camera, size and display policy stay Client-owned.
