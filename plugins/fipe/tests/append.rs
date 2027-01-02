//! An append to a shared Buffer leaves the edits made beside it.

use std::cell::{Cell, RefCell};
use std::io::Write as _;
use std::rc::Rc;

use reovim_client::Client;
use reovim_client_api::exec;
use reovim_kernel_interface::{Calls, Op, Rd, Rights};
use reovim_rig::Rig;
use reovim_sdk::{cell, cell::Open, encode, ops, walk::ROOT};
use reovim_text_api::{bytes, text};

fn line(ctx: &dyn Calls, text: &str) -> exec::LineResult {
    let rd = cell::resolve(ctx, ROOT, "/self/fipe/exec").unwrap();
    let h = ctx.open(rd, Rights::WRITE).unwrap();
    let mut caller = ctx;
    let output = exec::Call(&mut caller, h)
        .line(exec::Line {
            label: String::new(),
            surface: "/self/term".into(),
            text: text.into(),
        })
        .unwrap();
    ops::close(ctx, h).unwrap();
    reovim_sdk::decode(&ops::bytes(ctx, output).unwrap()).unwrap()
}

/// Whether the answer to `op` tells about a text.
fn tells(op: &Op) -> bool {
    match op {
        Op::Read { .. } => true,
        op => tells_the_end(op),
    }
}

/// Whether the answer to `op` tells where a text ends.
fn tells_the_end(op: &Op) -> bool {
    matches!(op, Op::Call { api, method: 0, .. } if *api == bytes::hash())
}

/// The peer's edit, if it is to come `now`.
fn edited(
    now: bool,
    peer: &RefCell<Client>,
    buffer: Rd,
    [left, made]: [&Cell<usize>; 2],
) {
    // The peer's own requests come through here as well.
    let Ok(mut peer) = peer.try_borrow_mut() else { return };
    if now {
        left.set(left.get() - 1);
        made.set(made.get() + 1);
        let edit = text::Edit { at: 0, len: 0, text: "Z".into() };
        peer.call_by_name(buffer, "replace", encode(&edit)).unwrap();
    }
}

/// A Buffer over the file `note`, and a second Client that edits it.
struct Shared {
    peer: Rc<RefCell<Client>>,
    buffer: Rd,
    path: String,
    /// The edits the peer may still make, and those it made.
    left: Rc<Cell<usize>>,
    made: Rc<Cell<usize>>,
}

impl Shared {
    fn new(rig: &Rig, content: &[u8]) -> Self {
        rig.file("note", content);
        let mut peer = rig.client();
        let note = peer.resolve("/module/fs/root/note").unwrap();
        let open = peer.resolve("/module/text/open").unwrap();
        let out = peer.call_by_name(open, "open", encode(&note)).unwrap();
        let buffer: Rd = reovim_sdk::decode(&out).unwrap();
        let path = format!("/module/text/{}", note.0);
        assert_eq!(peer.resolve(&path).unwrap(), buffer);
        Self {
            peer: Rc::new(RefCell::new(peer)),
            buffer,
            path,
            left: Rc::default(),
            made: Rc::default(),
        }
    }

    /// The peer puts a `Z` at the start right behind each answer that tells
    /// another Client about a text, `times` at most.
    fn beside(&self, rig: &Rig, times: usize) {
        self.behind(rig, tells, times);
    }

    /// The same behind each answer to what is `asked`.
    fn behind(&self, rig: &Rig, asked: fn(&Op) -> bool, times: usize) {
        self.left.set(times);
        let (peer, buffer) = (self.peer.clone(), self.buffer);
        let (left, made) = (self.left.clone(), self.made.clone());
        rig.observe(move |op| {
            let now = asked(op) && left.get() > 0;
            edited(now, &peer, buffer, [&left, &made]);
        });
    }

    fn text(&self) -> Vec<u8> {
        self.peer.borrow_mut().read_all(self.buffer).unwrap()
    }

    fn undo(&self) {
        self.peer
            .borrow_mut()
            .call_by_name(self.buffer, "undo", Vec::new())
            .unwrap();
    }

    /// Every edit of the peer, then `rest`.
    fn holds(&self, rest: &[u8]) {
        self.left.set(0);
        let text = self.text();
        let typed = text.iter().take_while(|&&byte| byte == b'Z').count();
        assert_eq!(typed, self.made.get(), "an edit of the peer is lost");
        assert!(text[typed..] == *rest, "{} bytes", text.len());
    }
}

#[test]
fn an_append_keeps_every_edit_made_while_it_runs() {
    for content in [&b""[..], b"one", &b"one\n".repeat(40_000)] {
        let rig = Rig::new("append-beside");
        let shared = Shared::new(&rig, content);
        let host = rig.scripted();
        shared.beside(&rig, 20);
        let run = format!("\"two\\n\" | append {}", shared.path);
        let done = line(&host.own(), &run);
        assert_eq!(done.tier, 0, "{done:?}");
        assert!(shared.made.get() > 0, "nobody edited beside it");
        shared.holds(&[content, b"two\n"].concat());
    }
}

#[test]
fn a_pour_keeps_every_edit_made_between_its_pieces() {
    let rig = Rig::new("pour-beside");
    let shared = Shared::new(&rig, b"one");
    rig.file("tail", b"first");
    let host = rig.utilities();
    let ctx = &host.own();
    let run = format!("follow /module/fs/root/tail | pour {}", shared.path);
    let result = line(ctx, &run);
    assert_eq!(result.tier, 0, "{result:?}");
    let mut stream = Open::stream(ctx, result.stream).unwrap();
    let tail = cell::resolve(ctx, ROOT, "/module/fs/root/tail").unwrap();
    for (now, then) in [("first", "onefirst"), ("firstnext", "onefirstnext")] {
        ops::put(ctx, tail, now.into()).unwrap();
        shared.beside(&rig, 20);
        let before = shared.made.get();
        assert_eq!(stream.more(ctx).unwrap(), (Vec::new(), false));
        assert!(shared.made.get() > before, "nobody edited beside it");
        shared.holds(then.as_bytes());
    }
    stream.close(ctx).unwrap();
}

/// `added` to the Buffer as the one piece of a stream.
fn poured(rig: &Rig, shared: &Shared, added: &[u8]) {
    rig.file("added", added);
    let host = rig.utilities();
    let ctx = &host.own();
    let run = format!("follow /module/fs/root/added | pour {}", shared.path);
    let result = line(ctx, &run);
    assert_eq!(result.tier, 0, "{result:?}");
    let mut stream = Open::stream(ctx, result.stream).unwrap();
    // Only between the look for the end and the insert, where it matters.
    shared.behind(rig, tells_the_end, 20);
    let before = shared.made.get();
    assert_eq!(stream.more(ctx).unwrap(), (Vec::new(), false));
    assert!(shared.made.get() > before, "nobody edited beside it");
    stream.close(ctx).unwrap();
}

#[test]
fn one_undo_takes_back_one_append_and_nothing_else() {
    let rig = Rig::new("append-undo");
    let shared = Shared::new(&rig, b"one\n");
    let host = rig.scripted();
    shared.beside(&rig, 20);
    let run = format!("\"two\\n\" | append {}", shared.path);
    assert_eq!(line(&host.own(), &run).tier, 0);
    shared.holds(b"one\ntwo\n");
    shared.undo();
    shared.holds(b"one\n");

    // Longer than one edit may be, and no cut may be inside a letter.
    let long = "x".to_string() + &"é".repeat(700_000);
    poured(&rig, &shared, long.as_bytes());
    shared.holds(&[b"one\n", long.as_bytes()].concat());
    shared.undo();
    shared.holds(b"one\n");
}

#[test]
fn long_bytes_that_are_no_text_arrive_once_and_in_order() {
    let rig = Rig::new("append-bytes");
    let shared = Shared::new(&rig, b"one\n");
    let added: Vec<u8> = (0..50_000_u32)
        .flat_map(|n| [&[0xff], &n.to_le_bytes()[..]].concat())
        .collect();
    poured(&rig, &shared, &added);
    shared.holds(&[b"one\n", &added[..]].concat());
}

#[test]
fn an_append_that_never_gets_its_turn_says_so_and_adds_nothing() {
    let rig = Rig::new("append-crowded");
    let shared = Shared::new(&rig, b"one\n");
    rig.file("tail", b"first");
    let host = rig.utilities();
    let ctx = &host.own();
    shared.beside(&rig, usize::MAX);
    let said = "the text changed at every try: 0 of 5 bytes were appended";
    let failed = line(ctx, &format!("\"two!\\n\" | append {}", shared.path));
    assert_eq!(failed.tier, 2, "{failed:?}");
    assert!(failed.fault.contains(said), "{failed:?}");
    shared.holds(b"one\n");

    let run = format!("follow /module/fs/root/tail | pour {}", shared.path);
    let result = line(ctx, &run);
    assert_eq!(result.tier, 0, "{result:?}");
    shared.left.set(usize::MAX);
    let mut stream = Open::stream(ctx, result.stream).unwrap();
    let (told, ended) = stream.more(ctx).unwrap();
    assert_eq!(String::from_utf8(told).unwrap(), format!("{said}\n"));
    assert!(!ended);
    assert!(stream.more(ctx).is_err());
    shared.holds(b"one\n");
}

#[test]
fn an_append_that_runs_out_of_room_says_how_much_got_in() {
    let rig = Rig::holding("append-room", 200_000);
    let shared = Shared::new(&rig, b"one\n");
    rig.file("added", &vec![0xff; 300_000]);
    let host = rig.utilities();
    let ctx = &host.own();
    let run = format!("follow /module/fs/root/added | pour {}", shared.path);
    let result = line(ctx, &run);
    assert_eq!(result.tier, 0, "{result:?}");
    let mut stream = Open::stream(ctx, result.stream).unwrap();
    let (told, _) = stream.more(ctx).unwrap();
    let added = shared.text().len() - b"one\n".len();
    assert!(added > 0 && added < 300_000, "{added}");
    let said = format!("NoSpace: {added} of 300000 bytes were appended\n");
    assert_eq!(String::from_utf8(told).unwrap(), said);
    assert!(stream.more(ctx).is_err());
}

/// Another program adds a `Z` to the file `note` behind each request but a
/// read: who reads to the end would never come to it.
fn added_beside(rig: &Rig) -> Rc<Cell<usize>> {
    let made = Rc::new(Cell::new(0));
    let (path, count) = (rig.dir().join("note"), made.clone());
    rig.observe(move |op| {
        if matches!(op, Op::Read { .. }) {
            return;
        }
        let mut file =
            std::fs::File::options().append(true).open(&path).unwrap();
        file.write_all(b"Z").unwrap();
        count.set(count.get() + 1);
    });
    made
}

/// Every `Z`, and `rest` once and in order between them.
fn file_holds(rig: &Rig, made: usize, rest: &str) {
    let held = String::from_utf8(rig.disk("note")).unwrap();
    assert!(made > 0, "nobody wrote beside it");
    assert_eq!(held.matches('Z').count(), made, "{held}");
    assert_eq!(held.replace('Z', ""), rest);
}

#[test]
fn an_append_to_a_file_keeps_what_another_program_adds() {
    for content in ["", "one\n"] {
        let rig = Rig::new("append-file");
        rig.file("note", content.as_bytes());
        let host = rig.scripted();
        let made = added_beside(&rig);
        let run = "\"two\\n\" | append /module/fs/root/note";
        let done = line(&host.own(), run);
        assert_eq!(done.tier, 0, "{done:?}");
        file_holds(&rig, made.get(), &format!("{content}two\n"));
    }
}

#[test]
fn a_pour_into_a_file_keeps_what_another_program_adds() {
    let rig = Rig::new("pour-file");
    rig.file("note", b"one");
    rig.file("tail", b"first");
    let host = rig.utilities();
    let ctx = &host.own();
    let run = "follow /module/fs/root/tail | pour /module/fs/root/note";
    let result = line(ctx, run);
    assert_eq!(result.tier, 0, "{result:?}");
    let mut stream = Open::stream(ctx, result.stream).unwrap();
    let tail = cell::resolve(ctx, ROOT, "/module/fs/root/tail").unwrap();
    let made = added_beside(&rig);
    for (now, then) in [("first", "onefirst"), ("firstnext", "onefirstnext")] {
        ops::put(ctx, tail, now.into()).unwrap();
        assert_eq!(stream.more(ctx).unwrap(), (Vec::new(), false));
        file_holds(&rig, made.get(), then);
    }
    stream.close(ctx).unwrap();
}

/// A file that the system lets grow to 4 KiB stands for a full disk.
#[test]
fn an_append_that_fills_the_disk_says_how_much_got_in() {
    const INSIDE: &str = "REOVIM_TEST_FULL_DISK";
    if std::env::var_os(INSIDE).is_none() {
        let limited = "trap '' XFSZ; ulimit -f 8; exec \"$0\" --exact \
                       an_append_that_fills_the_disk_says_how_much_got_in";
        // Through a pipe: the limit holds for a log file as well.
        let run = std::process::Command::new("sh")
            .args(["-c", limited])
            .arg(std::env::current_exe().unwrap())
            .env(INSIDE, "1")
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&run.stdout);
        assert!(said.contains("1 passed"), "{run:?}");
        return;
    }
    let rig = Rig::new("append-full");
    rig.file("note", b"one\n");
    let host = rig.scripted();
    let run =
        format!("\"{}\" | append /module/fs/root/note", "x".repeat(20_000));
    let failed = line(&host.own(), &run);
    let added = rig.disk("note").len() - b"one\n".len();
    assert!(added > 0 && added < 20_000, "{added}");
    let said = format!("no more: {added} of 20000 bytes were appended");
    assert_eq!(failed.tier, 2, "{failed:?}");
    assert!(failed.fault.contains(&said), "{failed:?}");

    // A stream counts its earlier pieces as well.
    rig.file("note", &[b'n'; 1000]);
    rig.file("tail", &[b'a'; 1000]);
    let run = "follow /module/fs/root/tail | pour /module/fs/root/note";
    let host = rig.utilities();
    let ctx = &host.own();
    let result = line(ctx, run);
    let mut stream = Open::stream(ctx, result.stream).unwrap();
    assert_eq!(stream.more(ctx).unwrap(), (Vec::new(), false));
    let tail = cell::resolve(ctx, ROOT, "/module/fs/root/tail").unwrap();
    ops::put(ctx, tail, vec![b'a'; 4000]).unwrap();
    let (told, _) = stream.more(ctx).unwrap();
    let added = rig.disk("note").len() - 1000;
    assert!(added > 1000 && added < 4000, "{added}");
    let said = format!("no more: {added} of 4000 bytes were appended\n");
    assert!(String::from_utf8(told).unwrap().ends_with(&said));
}
