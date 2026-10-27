# host

The host: the one place that touches the real machine.

- `os`: the only crate that knows the host. It picks a backend at
  build time — hosted, using the OS, or empty, answering
  `Unsupported` — so everything above it stays `no_std` + alloc.

`os::dirs` selects runtime, working and config directories; selecting the
config directory creates nothing. `os::fs::read_all` reads one opened file
to EOF, retaining that file across atomic pathname replacement. Concurrent
in-place writers do not provide an immutable filesystem snapshot.

`os::wake::pair` latches a coalesced notification without running work or
waiting on the sender. The owner uses `os::term::poll_woken` to wait on
terminal input or that notification, services its work, then waits again.
Ready input takes priority; waking does not transfer a Kernel or Client
context. The empty backend reports `Unsupported`.

An idle owner without terminal input can synchronously call
`wake::Receiver::wait(ms)`: true consumes an actual latched notification,
false means its timeout expired, and a closed notifier is an error. It does
not run or join worker code. Completion is available before notification;
empty backends retain their explicit `Unsupported` behavior.
