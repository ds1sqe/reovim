# Hosted terminal input

The std adapter owns the tty byte stream. `term::enter` enables raw mode,
starts one `reovim-input` thread and requests Kitty disambiguation. The
reader owns `/dev/tty`; no crossterm event reader competes for its bytes.
Crossterm still owns raw-mode restoration and terminal size queries.
Portable `term::Event`/`Key`, TUI key admission and the keyboard ABI stay
unchanged. Clients retain semantic key handling and presentation policy.

The reader decodes while the app initializes, saves or runs synchronous
work. It stamps bytes with their read-observation `Instant`, independently
of app polling. Bytes from one read share an observation time; a descheduled
reader cannot reconstruct an earlier physical arrival gap. These private
stamps determine decoding. `keyboard::Press.when` remains Host admission
time and `source` remains Host-owned identity.

The host-private `ESC_WAIT` is 10 ms, playing the role of Neovim's
`ttimeoutlen` (whose default is 50 ms). A user option is a later step.
The old adapter had no configured timeout; its decisions depended on
crossterm's bytes available at the time the app finally polled.

Before capability evidence, ESC followed by text within the window means
legacy Alt; after the window it means Escape then text. ESC followed by a
control key retains Escape then Ctrl-key. A lone Escape expires from its
first observation, even while the consumer is blocked. A pending incomplete
CSI/SS3 sequence that exceeds the deadline fails explicitly.

A valid Kitty flag response confirming disambiguation, or an actual encoded
Alt report, establishes explicit-Alt support for that terminal lifetime.
Then raw ESC followed by text means separate keys even in one read. Explicit
encoded Alt stays Alt. A request alone is not evidence; lifecycle restart
resets it. See the [Kitty keyboard protocol][kitty] for the wire grammar.

Supported input meanings are the existing Key variants: UTF-8/ASCII/control,
Tab, Backspace, plain/Shift/Ctrl Enter, arrows/Home/End, Escape and Alt-text.
The byte owner accepts CSI/SS3 navigation, CSI-u/Kitty and modifyOtherKeys,
including repeats, releases and shifted alternate codepoints. Complete
unsupported key/focus/mouse/reply packets are consumed without inserting
their parameter bytes. Invalid UTF-8, invalid encoded numbers, truncated
sequences and sequence overflow fail with `Error::Io`.

The decoded FIFO holds at most 1024 keys. The decoder holds at most 64
sequence bytes plus a 256-byte read buffer. It never blocks on a full FIFO:
full latches an input failure, wakes the consumer and stops the reader.
Polling checks the fault before and after taking an item and returns
`Error::Io`; it does not continue applying a queued prefix after that fault.
No silent loss, unbounded queue or retry loop follows input pressure.

The reader uses the existing wake pairs for readiness and stop. Native
locks cover bounded state access; no tty I/O, app work, user callback or
thread join runs under them. Main polling checks size before/after its wait,
capped at 20 ms, and returns Resize without another tty reader. Server wake
and signal handling retain their existing consumer path.

`leave` fences and wakes the reader, joins outside locks, drops its tty and
handoff, then restores the screen/cooked mode. Start/output failures unwind
that lifecycle too. Suspend stops and joins before SIGSTOP, then starts a
fresh reader on resume. Terminal closure ends input; malformed input and
reader failures surface through the existing host error path. The panic
hook avoids joining the reader from itself. Closing the terminal lifetime
cancels its pending input; it does not replay old keys into a new lifetime.

Decoder tests use synthetic observation times. Reader tests use real fd
poll/read/wake/FIFO paths with a stalled consumer, overflow, EOF, read error
and repeated shutdown. The app smoke exercises resize, suspend/resume,
terminal restoration, SIGTERM and hangup; native parity covers timed keys.

The explicit `reader_cpu_and_handoff_cost` test runs 12 native pipe workloads
of 102400 decoded keys, preserving semantic key/order checks. It reports
reader scheduler CPU and consumer thread CPU separately, plus 100000 empty
handoff polls with/without its receiver mutex and clock calibration. This
isolates the adapter; it is not an editing or tty-throughput benchmark.
Idle CPU samples bracket 200 ms with the reader observed asleep in procfs;
lock probe order alternates between rounds. All raw observations remain.
Raw observations and whole-startup/early-key comparisons qualify cost on
the measured host; main-thread startup spans exclude reader-thread CPU.

[kitty]: https://sw.kovidgoyal.net/kitty/keyboard-protocol/
