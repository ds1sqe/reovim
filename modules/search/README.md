# Search views

Experimental search/1 opens a readable Resource or a directory that declares
fs.scan/1. Container flags alone do not select directory search: a Buffer can
also contain children. Both paths use the same Fill and Vim Pattern matcher.

A view contains `matches` and `progress`. Hold a root READ handle while using
it; closing the last root reader cancels and removes the view and children.
Closing a child or a root WRITE-only handle does not cancel. An unopened
directory view holds no source handles, leases or traversal snapshots.
Directory work starts when a root reader drives the matches frontier.

`matches` is an unframed sequence of search/1 Match records: source Rd, byte
offset and byte length. Read at most 65,520 bytes for whole 24-byte rows.
Held rows are readable without work. At the frontier, Busy means continue,
empty bytes mean complete, and a terminal error remains observable after the
held rows. A view retains at most 65,536 rows; overflow is explicit NoSpace,
never silent truncation. Private file rows share that same retention budget.
Modify announces arriving rows or completion/error;
unchanged polls are quiet. Close/seek invalidate in-flight query generations.

## Directory policy

Traversal uses fs.scan/1, including its ordering, ignores and capacity rules
(owned by [the Fs declaration](../fs/api/src/lib.rs)). Results preserve DFS
file order and byte order within a file. Directory `from` is ignored.

Each file is read sequentially through source/1's captured lease extent,
without length probes or window rereads. Matcher pauses retain their window;
read-ahead is carried into the next window. Each owner turn reads at most
one 64 KiB chunk. The shared line bound is 1 MiB; read-ahead adds at most two
chunks, and the retained text/byte copies are bounded by that window.
A final zero-byte lease read validates detected backing changes before rows
are published. A lease is not an immutable filesystem snapshot.

A NUL in the first 8 KiB skips the file as binary. Invalid UTF-8 skips the
whole file: matches remain private until file validation completes. This
can delay the first public result until the first matching file finishes.
I/O, grant and line/matcher limit errors count as failed files; scanning
continues. Walk/retained-output limit errors terminate the query with the
rows already published. Single-source Search keeps its strict error policy.

The directory view declares directory/1. Its outcomes(first) method returns
up to 256 retained skipped/failed file details in traversal order, including
relative path, source identity (Rd(0) if lookup failed), reason and the closed
Kernel error name. Retention is capped at 16,384 records, matching scan's
file bound. `next=0` means the current retained end; consult progress/matches
for completion before assuming no more outcomes can arrive.

## Progress and query replacement

Resolve `progress` after every successful seek: each query has a fresh
Resource identity and creation time. Invalid patterns preserve the previous
query. Consumers choose the record by Info.apis, never by its byte length:

- Single-source views declare SDK progress/1: `{done,total}` in bytes.
- Directory views declare directory_progress/1:
  `{done,total,matched,skipped,failed}`. Done counts finished files, matched
  counts retained rows, skipped/failed count files. Total is zero until the
  final scan page discovers the total number of candidate files.

Reading progress never drives matching. Modify is emitted when its semantic
record changes. ETA arithmetic/presentation belongs to the Client; the
provider never resets ctime or formats a user-facing message.

## Public observer

With a resident server and the source under its Fs root:

```sh
cargo run -p reovim-module-search --example observe -- \
  /run/user/1000/reovim.sock /module/fs/root TODO 0
```

The hosted example prints source identities/byte matches and progress. A
nonzero final argument cancels after that many owner turns by closing the
root reader. It is a public API observer, not the directory grep CLI facade.
Synchronous Fs I/O on the current base can still block an owner turn;
placement/isolation is owned by the Runtime/Carrier/Parallel Fs work.
