# Mesh Module

The portable Module is loaded by TUI composition at `/self/mesh`.
[The API contract](api/README.md) owns its format, source identity,
publication, work admission and root-lease behavior. It derives from
Client draft/4, including pending edits, and owns no editing History.

`produce` is the pure `mesh.parse` producer, bound by app composition to
existing client.jobs and the hosted owned-job adapter. It receives an
encoded Capture and emits an encoded Snapshot. Malformed mesh is status
data; malformed Capture wire input is a Kernel Invalid error. No native
resource, Client context or handle reaches the worker.

Consumers call mesh_open.open once, retain a READ root handle, then call
mesh_open.pump outside paint. The two image Plugins can share that root.
`parsed` is a complete-record READ cell offering mesh/1. `source` is the
encoded draft Rd. Display reads never trigger capture, parse or polling.
One pump reads at most 64 KiB, or polls/admits one job, after observing the
draft generation. Capture/poll turns alternate while both exist; only the
latest pending capture remains. No elapsed-time loop or native wait runs
on the owner. No backend means a visible error, not an inline fallback.

Closing the last root lease releases source and job observers and retires
children. Already running work remains charged to host admission until it
finishes. Overflow restarts capture even at the same generation; Gone
retires the view. Stale, invalid or failed results never replace accepted
geometry. Worker results are checked for wire bounds, provenance, finite
coordinates and valid face references before publication.
