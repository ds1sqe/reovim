//! A client without a name whose link breaks: the server cannot know it
//! again, so it asks for nothing twice and leaves.

mod common;

use std::io::Write as _;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use common::Server;
use reovim_host::link;
use reovim_kernel_interface::wire::{self, MAX_FRAME_BYTES, Message};
use reovim_kernel_interface::{Op, Out, Reply};

/// How a reply is lost.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Break {
    /// The link ends for both sides.
    Ends,
    /// The link ends, but the server hears of it three seconds later.
    Late,
    /// The reply comes but cannot be read, and the server hears late too.
    Garbled,
}

const BREAKS: [Break; 3] = [Break::Ends, Break::Late, Break::Garbled];

/// What a cli over a link that broke left behind.
#[derive(Debug)]
struct Left {
    code: Option<i32>,
    out: String,
    said: String,
    /// How many links it opened, and whether one of them broke.
    links: usize,
    broke: bool,
}

/// Whether the reply to a message is the one to lose.
type Picks = Box<dyn FnMut(&Message, &Message) -> bool + Send>;

struct Relay {
    socket: String,
    how: Break,
    picks: Picks,
    links: Arc<AtomicUsize>,
    broke: Arc<AtomicBool>,
}

impl Relay {
    fn serve(mut self, listener: &link::Listener) {
        while let Ok(end) = link::accept(listener) {
            self.links.fetch_add(1, Ordering::Relaxed);
            let up = link::open(&self.socket).unwrap();
            self.carry(&end, &up);
            link::close(end);
            let late = 3 * u64::from(self.how != Break::Ends);
            std::thread::spawn(move || close(up, late));
        }
    }

    /// Frames both ways, until the client leaves or a reply is lost.
    fn carry(&mut self, end: &link::Link, up: &link::Link) {
        while let Ok(request) = link::recv(end, MAX_FRAME_BYTES)
            && self.passes(end, up, &request)
        {}
    }

    /// Whether the reply came through.
    fn passes(
        &mut self,
        end: &link::Link,
        up: &link::Link,
        ask: &[u8],
    ) -> bool {
        link::send(up, ask, MAX_FRAME_BYTES).unwrap();
        let answer = link::recv(up, MAX_FRAME_BYTES).unwrap();
        let lost = self.loses(ask, &answer);
        if lost && self.how == Break::Garbled {
            link::send(end, &[0xff], MAX_FRAME_BYTES).unwrap();
        }
        if !lost {
            link::send(end, &answer, MAX_FRAME_BYTES).unwrap();
        }
        !lost
    }

    fn loses(&mut self, request: &[u8], answer: &[u8]) -> bool {
        let (_, asked) = wire::decode(request).unwrap();
        let (_, reply) = wire::decode(answer).unwrap();
        let lost =
            !self.broke.load(Ordering::Relaxed) && (self.picks)(&asked, &reply);
        self.broke.fetch_or(lost, Ordering::Relaxed);
        lost
    }
}

fn close(link: link::Link, seconds: u64) {
    std::thread::sleep(Duration::from_secs(seconds));
    link::close(link);
}

/// `reovim cli` through a relay that loses the first reply `picks` takes,
/// which the server has done by then.
fn cli(
    server: &Server,
    how: Break,
    args: &[&str],
    stdin: &[u8],
    picks: impl FnMut(&Message, &Message) -> bool + Send + 'static,
) -> Left {
    static RUN: AtomicUsize = AtomicUsize::new(0);
    let run = RUN.fetch_add(1, Ordering::Relaxed);
    let path = server.dir.join(format!("relay{run}"));
    let listener = link::listen(path.to_str().unwrap()).unwrap();
    let links = Arc::new(AtomicUsize::new(0));
    let broke = Arc::new(AtomicBool::new(false));
    let relay = Relay {
        socket: server.socket.clone(),
        how,
        picks: Box::new(picks),
        links: links.clone(),
        broke: broke.clone(),
    };
    std::thread::spawn(move || relay.serve(&listener));
    let mut child = common::app(&server.dir)
        .args(["cli", "--socket", path.to_str().unwrap()])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    input.write_all(stdin).unwrap();
    // A pipe stays open: only the lost link can end the wait for a line.
    let open = Duration::from_secs(5 * u64::from(args.is_empty()));
    std::thread::spawn(move || {
        std::thread::sleep(open);
        drop(input);
    });
    let out = child.wait_with_output().unwrap();
    Left {
        code: out.status.code(),
        out: String::from_utf8(out.stdout).unwrap(),
        said: String::from_utf8(out.stderr).unwrap(),
        links: links.load(Ordering::Relaxed),
        broke: broke.load(Ordering::Relaxed),
    }
}

const UNANSWERED: &str = "reovim: link gone, the answer is lost; \
                          the command may have taken effect\n";

fn left_at_once(left: &Left) {
    assert!(left.broke, "{left:?}");
    assert_eq!((left.code, left.links), (Some(1), 1), "{left:?}");
}

#[test]
fn a_write_whose_answer_is_lost_is_done_once() {
    let server = Server::start("lost-write");
    for how in BREAKS {
        server.file("log", b"one\n");
        let log = server.dir.join("log");
        let line = "\"two\\n\" | append /module/fs/root/log";
        let left = cli(&server, how, &["-c", line], b"", move |_, _| {
            std::fs::read(&log).unwrap() != b"one\n"
        });
        left_at_once(&left);
        assert_eq!(left.said, UNANSWERED, "{how:?}");
        assert_eq!(server.disk("log"), b"one\ntwo\n", "{how:?}");

        let name = format!("made-{how:?}");
        let made = server.dir.join(&name);
        let line = format!("\"new\" | put /module/fs/root/{name}");
        let left = cli(&server, how, &["-c", &line], b"", move |_, _| {
            std::fs::read(&made).is_ok_and(|bytes| bytes == b"new")
        });
        left_at_once(&left);
        assert_eq!(left.said, UNANSWERED, "{how:?}");
        assert_eq!(server.disk(&name), b"new", "{how:?}");
    }
}

fn reads(_: &Message, reply: &Message) -> bool {
    let Message::Reply(Reply::Ready(Ok(Out::Bytes(bytes)))) = reply else {
        return false;
    };
    bytes == b"kept\n"
}

#[test]
fn a_read_whose_answer_is_lost_fails() {
    let server = Server::start("lost-read");
    server.file("note", b"kept\n");
    for how in BREAKS {
        let args = ["cat", "/module/fs/root/note"];
        let left = cli(&server, how, &args, b"", reads);
        left_at_once(&left);
        assert_eq!((left.out.as_str(), left.said.as_str()), ("", UNANSWERED));
    }
}

/// No line after the lost one runs, and the loss is told of once.
#[test]
fn lines_from_a_pipe_end_with_the_link() {
    let server = Server::start("lost-lines");
    server.file("note", b"kept\n");
    for how in BREAKS {
        let lines =
            b"cat /module/fs/root/note\n\"x\" | put /module/fs/root/x\n";
        let left = cli(&server, how, &[], lines, reads);
        left_at_once(&left);
        assert_eq!(left.said, UNANSWERED, "{how:?}");
        assert!(!server.dir.join("x").exists(), "{how:?}");
    }
}

fn third_since() -> impl FnMut(&Message, &Message) -> bool {
    let mut passed = 0;
    move |asked, _| {
        let since = matches!(asked, Message::Request(Op::Since { .. }));
        passed += u32::from(since);
        since && passed == 3
    }
}

/// A link that breaks while nothing is asked but what to serve.
#[test]
fn a_cli_that_waits_for_a_line_ends_with_the_link() {
    let server = Server::start("lost-wait");
    server.file("note", b"kept\n");
    for how in BREAKS {
        let start = Instant::now();
        let line = b"cat /module/fs/root/note\n";
        let left = cli(&server, how, &[], line, third_since());
        left_at_once(&left);
        assert_eq!(left.out, "kept\n", "{how:?}");
        assert_eq!(left.said, "reovim: link gone\n", "{how:?}");
        assert!(start.elapsed() < Duration::from_secs(3), "{how:?}");
    }
}

#[test]
fn a_run_that_follows_ends_with_the_link() {
    let server = Server::start("lost-follow");
    let watch = "watch /session";
    for how in BREAKS {
        let start = Instant::now();
        let left = cli(&server, how, &["-c", watch], b"", third_since());
        left_at_once(&left);
        assert_eq!(left.said, UNANSWERED, "{how:?}");
        assert!(start.elapsed() < Duration::from_secs(3), "{how:?}");
    }
}

/// Whichever reply is lost, from the first on.
#[test]
fn every_lost_reply_ends_the_cli() {
    let server = Server::start("lost-any");
    for at in 0.. {
        server.file("log", b"one\n");
        let mut left = at;
        let line = "\"two\\n\" | append /module/fs/root/log";
        let args = ["-c", line];
        let left = cli(&server, Break::Late, &args, b"", move |_, _| {
            left -= 1;
            left < 0
        });
        let log = String::from_utf8(server.disk("log")).unwrap();
        if !left.broke {
            assert_eq!((left.code, log.as_str()), (Some(0), "one\ntwo\n"));
            assert!(at > 5, "only {at} replies");
            return;
        }
        left_at_once(&left);
        // Without an answer to its Connect there is no server to it.
        let said = if at == 0 { "reovim: no server at " } else { UNANSWERED };
        assert!(left.said.starts_with(said), "{at}: {left:?}");
        assert!(["one\n", "one\ntwo\n"].contains(&&*log), "{at}: {log}");
    }
}
