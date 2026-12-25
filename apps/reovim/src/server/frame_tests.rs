//! A held committed reply cannot stop local input or duplicate on reconnect.

use super::*;
use std::cell::RefCell;
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use crate::tui::history_tests::{ARTIFACTS, CHILD, SOCKET, Session, launch};
use reovim_client::{Calls, Clip, Hash, Host};
use reovim_client_api::draft;
use reovim_client_tui::Tui;
use reovim_host::term;
use reovim_kernel_interface::wire::{self, Message};
use reovim_rig::{DISK_WAIT, Rig, opened, typed};
use reovim_sdk::{decode, ops};
use reovim_text_api::{
    SAVE_STATUS_BYTES, history, open, publish, seen, text, write_guard,
};

const TEST: &str = concat!(
    "server::frame_tests::",
    "held_flush_keeps_painting_and_reconnects_without_duplicate_effects"
);

#[test]
fn held_flush_keeps_painting_and_reconnects_without_duplicate_effects() {
    if std::env::var_os(CHILD).is_some() {
        child();
        return;
    }
    let root = PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tmp/tcx/08-t2/held-frame-pty"
    ));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("file"), b"before\n").unwrap();
    let control_path = root.join("control.sock");
    let _ = std::fs::remove_file(&control_path);
    let listener = UnixListener::bind(&control_path).unwrap();
    listener.set_nonblocking(true).unwrap();
    let kernel =
        Rc::new(Kernel::new(clock::now, Heap::default, Limits::default()));
    for (name, booted) in [
        ("fs", reovim_module_fs::boot(root.to_str().unwrap())),
        ("text", reovim_module_text::boot("")),
    ] {
        kernel.load(name, booted.module, booted.drivers).unwrap();
    }
    let socket = root.join("server.sock");
    let mut links = Links::listen(socket.to_str().unwrap(), None, &kernel)
        .unwrap_or_else(|error| panic!("{error}"));
    let session = Session(format!("reovim-held-frame-{}", std::process::id()));
    launch(&session, &socket, &root, TEST);
    let mut control = connected(&listener, &mut links, &kernel);
    control.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut rd = [0; 8];
    control.read_exact(&mut rd).unwrap();
    let over = reovim_kernel_interface::Rd(u64::from_le_bytes(rd));
    session.run(&["send-keys", "-t", "history", "-l", "--", "A first\x1b"]);
    let (held, original) = committed(&mut links, &kernel);
    let mut observer = crate::local::Local::client(&kernel, None).unwrap();
    assert_eq!(observer.read_all(over).unwrap(), b"before first\n");
    session.run(&["send-keys", "-t", "history", "-l", "--", "A later\x1b"]);
    marker(&mut control, b'L');
    // No server progress between the held reply and this painted local input.
    assert_eq!(observer.read_all(over).unwrap(), b"before first\n");
    drop(held);
    let end = Instant::now() + DISK_WAIT;
    control.set_nonblocking(true).unwrap();
    let mut reconnected = false;
    let mut replayed = false;
    while !complete(&mut control) {
        assert!(Instant::now() < end, "reconnect did not settle");
        if !links.has_message() {
            thread::yield_now();
            continue;
        }
        let (connect, replay) = recovery(&links, &original);
        reconnected |= connect;
        replayed |= replay;
        links.step(&kernel, Some(Duration::ZERO));
    }
    assert!(reconnected, "named caller never reconnected");
    assert!(replayed, "uncertain request did not retain its encoded sequence");
    let actual = snapshot(&mut observer, over);
    assert_eq!(actual, serial());
    assert_eq!(std::fs::read(root.join("file")).unwrap(), actual.0);
    std::fs::remove_file(control_path).unwrap();
}

fn connected(
    listener: &UnixListener,
    links: &mut Links,
    kernel: &Kernel,
) -> UnixStream {
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok((stream, _)) = listener.accept() {
            return stream;
        }
        assert!(Instant::now() < end, "editor did not finish startup");
        links.step(kernel, Some(Duration::from_millis(1)));
    }
}

fn committed(
    links: &mut Links,
    kernel: &Kernel,
) -> (SyncSender<Answer>, Vec<u8>) {
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        assert!(Instant::now() < end, "editor did not flush");
        if !links.has_message() {
            thread::yield_now();
            continue;
        }
        if let Some(Inbound::Request { bytes, .. }) = &links.queued
            && matches!(wire::decode(bytes), Some((_, Message::Request(
                Op::Call { api, method: 1, .. }
            ))) if api == seen::hash())
        {
            return commit_queued(links, kernel);
        }
        links.step(kernel, Some(Duration::ZERO));
    }
}

fn commit_queued(
    links: &mut Links,
    kernel: &Kernel,
) -> (SyncSender<Answer>, Vec<u8>) {
    let Some(Inbound::Request { link, bytes, answer }) = links.queued.take()
    else {
        unreachable!()
    };
    let reply = links
        .connections
        .entry(link)
        .or_default()
        .handle(kernel, &bytes, &mut links.files)
        .unwrap();
    assert!(matches!(
        wire::decode(&reply),
        Some((_, Message::Reply(Reply::Ready(Ok(_)))))
    ));
    (answer, bytes)
}

fn recovery(links: &Links, original: &[u8]) -> (bool, bool) {
    let Some(Inbound::Request { bytes, .. }) = &links.queued else {
        return (false, false);
    };
    let connect = matches!(wire::decode(bytes), Some((_, Message::Connect {
        credential, session: Some(_),
    })) if credential == b"held-frame");
    (connect, bytes == original)
}

fn marker(control: &mut UnixStream, expected: u8) {
    let mut byte = [0];
    control.read_exact(&mut byte).unwrap();
    assert_eq!(byte, [expected]);
}

fn complete(control: &mut UnixStream) -> bool {
    let mut byte = [0];
    match control.read(&mut byte) {
        Ok(1) => {
            assert_eq!(byte, [b'D']);
            true
        }
        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => false,
        other => panic!("editor completion: {other:?}"),
    }
}

fn child() {
    let socket = std::env::var(SOCKET).unwrap();
    let root = PathBuf::from(std::env::var_os(ARTIFACTS).unwrap());
    let client =
        crate::remote::Remote::client(&socket, b"held-frame".to_vec(), None)
            .unwrap_or_else(|error| panic!("{error}"));
    let host =
        crate::client::over(client).unwrap_or_else(|error| panic!("{error}"));
    let mut tui = editor(&host);
    let draft = tui.over().unwrap();
    let over = ops::lookup(&host.own(), draft, "over").unwrap();
    let over: reovim_kernel_interface::Rd =
        decode(&ops::bytes(&host.own(), over).unwrap()).unwrap();
    let h = host.own().open(draft, Rights::READ | Rights::WRITE).unwrap();
    let mut control = UnixStream::connect(root.join("control.sock")).unwrap();
    term::enter().unwrap();
    control.write_all(&over.0.to_le_bytes()).unwrap();
    let frame = host.wire().frame_scope();
    let mut shape = None;
    let mut admitted = Vec::new();
    let mut later = false;
    let mut saving = None;
    let end = Instant::now() + DISK_WAIT;
    loop {
        assert!(Instant::now() < end, "held editor did not settle");
        host.poll_owned();
        host.serve();
        let event = term::poll(1).unwrap();
        let escaped = matches!(event, Some(term::Event::Key(term::Key::Esc)));
        crate::tui::history_tests::key(&mut tui, &mut admitted, event.as_ref());
        let shown = tui.frame(80, 24).unwrap();
        crate::tui::history_tests::painted(&shown, &mut shape);
        let bytes = ops::whole(&host.own(), h).unwrap();
        let calls = host.own();
        let mut ctx: &dyn Calls = &calls;
        let status = draft::Call(&mut ctx, h).status().unwrap();
        if !later && escaped && bytes == b"before first later\n" {
            assert!(status.pending);
            assert!(
                shown
                    .lines
                    .iter()
                    .any(|line| line.contains("before first later"))
            );
            control.write_all(b"L").unwrap();
            later = true;
        }
        if later && !status.pending && saving.is_none() {
            let job = publish::Call(&mut ctx, h).start_save(0).unwrap();
            saving = Some(calls.open(job, Rights::READ).unwrap());
        }
        if saving.is_some_and(|save| saved(&calls, save)) {
            break;
        }
    }
    drop(frame);
    term::leave().unwrap();
    control.write_all(b"D").unwrap();
}

fn saved(calls: &dyn Calls, save: reovim_kernel_interface::Handle) -> bool {
    let status: publish::Status =
        decode(&ops::read(calls, save, 0, SAVE_STATUS_BYTES).unwrap()).unwrap();
    if !status.done {
        return false;
    }
    assert_eq!(status.error, "");
    true
}

fn editor(host: &Rc<Host>) -> Tui {
    let editor = reovim_plugin_vim_host::Editor::new();
    let held = Rc::downgrade(host);
    editor.on_command(move |runs| {
        held.upgrade().unwrap().commanded(runs);
    });
    let table: reovim_client::dev::Table =
        Box::new(move |_| Some(("vim".into(), editor.booted())));
    let clip = Clip::new(Box::new(|| Ok(Vec::new())), Box::new(|_| Ok(())));
    let mut tui = opened(host, table, clip, "", Some("file"), None).unwrap();
    tui.frame(80, 24).unwrap();
    tui
}

fn snapshot(
    client: &mut reovim_client::Client,
    over: reovim_kernel_interface::Rd,
) -> (Vec<u8>, history::Tree) {
    let bytes = client.read_all(over).unwrap();
    let h = client.open(over, Rights::READ).unwrap();
    let tree = history::Call(client.tree(), h).tree().unwrap();
    (bytes, tree)
}

fn serial() -> (Vec<u8>, history::Tree) {
    let rig = Rig::new("held-frame-serial");
    rig.file("file", b"before\n");
    let host = rig.host();
    let mut tui = editor(&host);
    typed(&mut tui, "A first<Esc>A later<Esc>");
    let draft = tui.over().unwrap();
    let calls = host.own();
    let h = calls.open(draft, Rights::WRITE).unwrap();
    let mut ctx: &dyn Calls = &calls;
    publish::Call(&mut ctx, h).save().unwrap();
    let draft = tui.over().unwrap();
    let over = ops::lookup(&host.own(), draft, "over").unwrap();
    let over = decode(&ops::bytes(&host.own(), over).unwrap()).unwrap();
    snapshot(&mut rig.client(), over)
}

#[test]
fn forced_exit_does_not_wait_for_a_remote_flush_reply() {
    let rig = Rig::new("remote-quit");
    rig.file("file", b"before\n");
    let kernel =
        Rc::new(Kernel::new(clock::now, Heap::default, Limits::default()));
    for (name, booted) in [
        ("fs", reovim_module_fs::boot(rig.dir().to_str().unwrap())),
        ("text", reovim_module_text::boot("")),
    ] {
        kernel.load(name, booted.module, booted.drivers).unwrap();
    }
    let socket = rig.dir().join("q.sock").to_string_lossy().into_owned();
    let mut links = Links::listen(&socket, None, &kernel)
        .unwrap_or_else(|error| panic!("{error}"));
    let (send, receive) = sync_channel(1);
    let (open, opens) = sync_channel(0);
    let client = thread::spawn(move || {
        let client =
            crate::remote::Remote::client(&socket, b"quit".to_vec(), None)
                .unwrap_or_else(|error| panic!("{error}"));
        let host = crate::client::over(client)
            .unwrap_or_else(|error| panic!("{error}"));
        let fipe = reovim_plugin_fipe::boot();
        host.load("fipe", fipe.module, fipe.drivers).unwrap();
        let mut tui = editor(&host);
        let pointer =
            ops::lookup(&host.own(), tui.over().unwrap(), "over").unwrap();
        let over = decode(&ops::bytes(&host.own(), pointer).unwrap()).unwrap();
        open.send(()).unwrap();
        let _frame = host.wire().frame_scope();
        typed(&mut tui, "A first<Esc>");
        let end = Instant::now() + Duration::from_secs(10);
        while receive.try_recv().is_err() {
            assert!(Instant::now() < end);
            host.poll_owned();
            thread::yield_now();
        }
        assert_eq!(
            typed(&mut tui, ":qa!<CR>"),
            reovim_client_tui::Step::Quit(0),
            "{}",
            reovim_rig::said(&mut tui)
        );
        over
    });
    // Opening is not a part of the wait for the flush. The editor types only
    // once its word is taken here, so no flush is served before that.
    while opens.try_recv().is_err() {
        assert!(!client.is_finished(), "editor did not open");
        links.step(&kernel, Some(Duration::from_millis(1)));
    }
    let (_held, _) = committed(&mut links, &kernel);
    send.send(()).unwrap();
    let end = Instant::now() + Duration::from_secs(10);
    while !client.is_finished() {
        assert!(Instant::now() < end, "quit waited for the held reply");
        thread::yield_now();
    }
    let over = client.join().unwrap();
    let mut peer = crate::local::Local::client(&kernel, None).unwrap();
    assert_eq!(peer.read_all(over).unwrap(), b"before first\n");
    assert_eq!(rig.disk("file"), b"before\n");
}

/// What the server beside [`beside_silence`] does.
const SPEAKS: u8 = 0;
const SILENT: u8 = 1;
/// It speaks up to its answer to an undo, a redo or a save, no further.
const STEPS: u8 = 2;
/// It has the request to start a save and falls silent before the answer.
const GETS: u8 = 3;
/// As [`GETS`], and somebody else writes the file meanwhile.
const MEETS: u8 = 4;
/// Another Client edits `other`, and the server speaks from then on.
const PEERS: u8 = 5;
/// As [`MEETS`], but a new file takes the place of the old one.
const SWAPS: u8 = 6;
/// As [`MEETS`], but the file is deleted.
const REMOVES: u8 = 7;
/// Another Client edits `other`. From then on the server answers as many
/// asks as this state is above [`CUTS`], and falls silent at the next one.
const PEER_CUTS: u8 = 64;
const CUTS: u8 = 32;

fn steps(links: &Links) -> bool {
    let Some(Inbound::Request { bytes, .. }) = &links.queued else {
        return false;
    };
    matches!(wire::decode(bytes), Some((_, Message::Request(
        Op::Call { api, method, .. }
    ))) if (api, method) == (seen::hash(), 0)
        || starts_save(api))
}

/// Whether the next request is anything but one for events.
fn asks(links: &Links) -> bool {
    let Some(Inbound::Request { bytes, .. }) = &links.queued else {
        return false;
    };
    matches!(wire::decode(bytes), Some((_, Message::Request(op)))
        if !matches!(op, Op::Since { .. }))
}

/// The state after one more ask.
const fn answers(state: u8) -> u8 {
    if state == CUTS { SILENT } else { state - 1 }
}

fn starts_save(api: Hash) -> bool {
    let creation = reovim_fs_api::creation::hash();
    let make = reovim_fs_api::fs::hash();
    [publish::hash(), write_guard::hash(), creation, make].contains(&api)
}

thread_local! {
    /// What the server beside the editor of this thread does.
    static SERVER: RefCell<Option<Arc<AtomicU8>>> =
        const { RefCell::new(None) };
}

/// Run `work` on an editor of `file` beside a server that does as `work`
/// sets its last argument.
fn beside_silence<T, W>(name: &str, bytes: &[u8], work: W) -> (Rig, T)
where
    T: Send + 'static,
    W: FnOnce(&Rc<Host>, &mut Tui, &Arc<AtomicU8>) -> T + Send + 'static,
{
    let rig = Rig::new(name);
    rig.file("file", bytes);
    let link = rig.dir().join("link");
    std::os::unix::fs::symlink("file", link).unwrap();
    let kernel =
        Rc::new(Kernel::new(clock::now, Heap::default, Limits::default()));
    for (name, booted) in [
        ("fs", reovim_module_fs::boot(rig.dir().to_str().unwrap())),
        ("text", reovim_module_text::boot("")),
        ("hex", reovim_module_hex::boot("")),
    ] {
        kernel.load(name, booted.module, booted.drivers).unwrap();
    }
    let socket = rig.dir().join("s.sock").to_string_lossy().into_owned();
    let mut links = Links::listen(&socket, None, &kernel)
        .unwrap_or_else(|error| panic!("{error}"));
    let silent = Arc::new(AtomicU8::new(SPEAKS));
    let stops = silent.clone();
    let client = thread::spawn(move || {
        let client =
            crate::remote::Remote::client(&socket, b"silent".to_vec(), None)
                .unwrap_or_else(|error| panic!("{error}"));
        let host = crate::client::over(client)
            .unwrap_or_else(|error| panic!("{error}"));
        let fipe = reovim_plugin_fipe::boot();
        host.load("fipe", fipe.module, fipe.drivers).unwrap();
        let mut tui = editor(&host);
        host.bound_waits();
        SERVER.set(Some(stops.clone()));
        work(&host, &mut tui, &stops)
    });
    let end = Instant::now() + 4 * DISK_WAIT;
    while !client.is_finished() {
        assert!(Instant::now() < end, "the editor waits for the server");
        let state = silent.load(Ordering::SeqCst);
        if state == PEERS || state >= PEER_CUTS {
            peer_edits(&kernel, "/module/fs/root/other");
            let next = state.checked_sub(CUTS).unwrap_or(SPEAKS);
            silent.store(next, Ordering::SeqCst);
            continue;
        }
        // A step of the links takes also what comes while it waits.
        if state == SILENT || state != SPEAKS && !links.has_message() {
            thread::sleep(Duration::from_millis(1));
            continue;
        }
        if state >= CUTS && asks(&links) {
            silent.store(answers(state), Ordering::SeqCst);
        }
        if state == CUTS && silent.load(Ordering::SeqCst) == SILENT {
            continue;
        }
        if (GETS..CUTS).contains(&state) && steps(&links) {
            meanwhile(&rig, state);
            silent.store(SILENT, Ordering::SeqCst);
            continue;
        }
        let stops = state == STEPS && steps(&links);
        links.step(&kernel, Some(Duration::from_millis(1)));
        if stops {
            silent.store(SILENT, Ordering::SeqCst);
        }
    }
    (rig, client.join().unwrap())
}

/// What somebody else does to the file while the server is silent.
fn meanwhile(rig: &Rig, state: u8) {
    let file = rig.dir().join("file");
    match state {
        MEETS => std::fs::write(file, b"theirs\n").unwrap(),
        SWAPS => {
            rig.file("new", b"theirs\n");
            std::fs::rename(rig.dir().join("new"), file).unwrap();
        }
        REMOVES => std::fs::remove_file(file).unwrap(),
        _ => {}
    }
}

fn peer_edits(kernel: &Rc<Kernel>, source: &str) {
    let mut peer = crate::local::Local::client(kernel, None).unwrap();
    let source = peer.resolve(source).unwrap();
    let opener = peer.resolve("/module/text/open").unwrap();
    let h = peer.open(opener, Rights::WRITE).unwrap();
    let buffer = open::Call(peer.tree(), h).open(source).unwrap();
    let h = peer.open(buffer, Rights::WRITE).unwrap();
    let edit = text::Edit { at: 0, len: 0, text: "PEER ".into() };
    text::Call(peer.tree(), h).replace(edit).unwrap();
}

fn turn(host: &Host, tui: &mut Tui) {
    host.poll_owned();
    host.serve();
    tui.tick().unwrap();
}

/// Turns enough for a server that speaks to answer. On a loaded machine
/// only those count in which it was heard.
fn turns(host: &Host, tui: &mut Tui) {
    let server = SERVER.with_borrow(Clone::clone).unwrap();
    let end = Instant::now() + DISK_WAIT;
    let mut heard = 0;
    while heard < 50 {
        assert!(Instant::now() < end, "the server is not heard");
        turn(host, tui);
        thread::sleep(Duration::from_millis(1));
        let state = server.load(Ordering::SeqCst);
        let answers = host.unheard() < 5_000_000;
        let edits = state == PEERS || state >= PEER_CUTS;
        heard += u8::from(state == SILENT || answers && !edits);
    }
}

#[test]
fn keys_go_on_while_the_server_says_nothing() {
    let (_, shown) = beside_silence(
        "silent-keys",
        b"before\nsecond\n",
        |host, tui, silent| {
            silent.store(SILENT, Ordering::SeqCst);
            let begun = Instant::now();
            for key in ["i", "h", "e", "<Esc>", "j", "x", ":s/n/N/<CR>"] {
                typed(tui, key);
                host.poll_owned();
                host.serve();
            }
            assert!(begun.elapsed() < Duration::from_secs(2), "a key waited");
            // A save refused in the end says so by name, and the editor
            // stays.
            for (save, name) in [
                (":w<CR>", "file"),
                (":wq<CR>", "file"),
                (":w other<CR>", "other"),
                (":1,1w! other<CR>", "other"),
            ] {
                typed(tui, save);
                let shown = tui.frame(80, 24).unwrap().status;
                let word = format!(
                    "not written: \"{name}\": the server does not answer"
                );
                assert!(shown.contains(&word), "{save} {shown}");
            }
            tui.frame(80, 24).unwrap().lines.join("\n")
        },
    );
    for line in ["hebefore", "scoNd"] {
        assert!(shown.contains(line), "{shown}");
    }
}

fn written(host: &Host, tui: &mut Tui) {
    let end = Instant::now() + 3 * DISK_WAIT;
    let mut shown = String::new();
    while !shown.contains(" written") || shown.contains("not known") {
        assert!(Instant::now() < end, "{shown}");
        turn(host, tui);
        shown = tui.frame(80, 24).unwrap().status;
        assert!(!shown.contains("not written"), "{shown}");
    }
}

/// Turns until the save under way has ended, however long the disk takes.
fn save_ends(host: &Host, tui: &mut Tui) {
    let end = Instant::now() + 3 * DISK_WAIT;
    while reovim_rig::save_state(host).unwrap().phase == "running" {
        assert!(Instant::now() < end, "the save never ended");
        turn(host, tui);
    }
    turns(host, tui);
}

/// Turns until the server has done its last step, as [`STEPS`] has it.
fn falls_silent(host: &Host, tui: &mut Tui, state: &AtomicU8) {
    let end = Instant::now() + DISK_WAIT;
    while state.load(Ordering::SeqCst) != SILENT {
        assert!(Instant::now() < end, "the last step never came");
        turn(host, tui);
    }
}

/// `keys` typed at a silent server and a save it answers late: every edit
/// is its own undo step, and all are on the disk.
fn late(name: &str, file: &[u8], view: &'static str, keys: &str) -> Vec<u8> {
    late_as(name, file, view, keys, (":w<CR>", "file"))
}

/// As [`late`], with the save and the file that it writes.
fn late_as(
    name: &str,
    file: &[u8],
    view: &'static str,
    keys: &str,
    (save, written_to): (&'static str, &str),
) -> Vec<u8> {
    let keys = String::from(keys);
    let (rig, ()) = beside_silence(name, file, move |host, tui, silent| {
        typed(tui, view);
        turns(host, tui);
        silent.store(SILENT, Ordering::SeqCst);
        typed(tui, &keys);
        turn(host, tui);
        let speaks = silent.clone();
        let later = thread::spawn(move || {
            thread::sleep(Duration::from_millis(400));
            speaks.store(SPEAKS, Ordering::SeqCst);
        });
        typed(tui, save);
        later.join().unwrap();
        written(host, tui);
    });
    rig.disk(written_to)
}

#[test]
fn edits_of_a_late_server_stay_apart_in_a_text() {
    let keys = "AA<Esc>".repeat(40) + "u";
    let disk = late("late-text", b"one\ntwo\n", "", &keys);
    assert_eq!(disk, ["one", &"A".repeat(39), "\ntwo\n"].concat().as_bytes());
}

#[test]
fn edits_of_a_late_server_stay_apart_in_a_hex_view() {
    let disk =
        late("late-hex", b"OPQRSTUV\n", ":mount hex<CR>10l", "r5lr5lr4u");
    assert_eq!(disk, b"UPQRSTUV\n");
}

#[test]
fn edits_of_a_late_server_stay_apart_over_64_mib() {
    let mut file = vec![b'x'; 65 << 20];
    file[..8].copy_from_slice(b"OPQRSTUV");
    let disk = late("late-large", &file, ":mount hex<CR>10l", "r5lr5lr4u");
    file[0] = b'U';
    assert!(disk == file, "{:?}", &disk[..8]);
}

/// All room for requests is taken, by answers that nobody collected yet:
/// what is typed then is kept, and sent once there is room.
#[test]
fn keys_typed_without_room_for_a_request_are_kept() {
    let file = b"abcdef\n";
    let (rig, ()) = beside_silence("no-room", file, |host, tui, _| {
        let mut asked = Vec::new();
        for _ in 0..50 {
            turn(host, tui);
            let mut wire = host.wire();
            let ask = || wire.submit_owned(Op::Info { rd: Rd(0) }).ok();
            asked.extend(std::iter::from_fn(ask));
        }
        let end = Instant::now() + DISK_WAIT;
        while host.unheard() > 0 {
            assert!(Instant::now() < end, "no answer");
            host.wire().poll_owned();
        }
        typed(tui, "xxxu");
        for id in asked {
            host.wire().take_completion(id);
        }
        typed(tui, ":w<CR>");
        written(host, tui);
    });
    assert_eq!(rig.disk("file"), b"cdef\n");
}

/// The server falls silent with the undo in hand, or once it has made it
/// and before it says what the text is now: the undo is not asked for
/// again, and the keys behind it change the text that it leaves.
#[test]
fn an_undo_that_a_silence_cuts_is_made_once() {
    cut_undo("held-undo", GETS);
    cut_undo("cut-undo", STEPS);
}

fn cut_undo(name: &str, cut: u8) {
    let file = b"abcdef\n";
    let (rig, ()) = beside_silence(name, file, move |host, tui, silent| {
        typed(tui, "xxx");
        turns(host, tui);
        silent.store(cut, Ordering::SeqCst);
        typed(tui, "u");
        falls_silent(host, tui, silent);
        typed(tui, "$x");
        let waits = |tui: &mut Tui| {
            let lines = tui.frame(80, 24).unwrap().lines;
            lines.iter().any(|line| line.contains("waiting for write"))
        };
        assert!(waits(tui));
        silent.store(SPEAKS, Ordering::SeqCst);
        let end = Instant::now() + DISK_WAIT;
        while waits(tui) {
            assert!(Instant::now() < end, "still waiting");
            turn(host, tui);
        }
        typed(tui, ":w<CR>");
        written(host, tui);
    });
    assert_eq!(rig.disk("file"), b"cde\n", "{name}");
}

#[test]
fn a_repeat_typed_behind_a_late_refused_redo_runs() {
    let disk = late("late-repeat", b"abcdef\n", "", "x<C-r>.");
    assert_eq!(disk, b"cdef\n");
}

/// The server has the text and falls silent before the editor holds the
/// job: the save is followed to its end, and not told of as refused.
#[test]
fn a_save_that_a_silence_cuts_is_told_of_once_done() {
    let (rig, ()) = beside_silence("cut-save", b"ab\n", |host, tui, silent| {
        typed(tui, "x");
        turns(host, tui);
        silent.store(STEPS, Ordering::SeqCst);
        typed(tui, ":w<CR>");
        falls_silent(host, tui, silent);
        silent.store(SPEAKS, Ordering::SeqCst);
        written(host, tui);
    });
    assert_eq!(rig.disk("file"), b"b\n");
}

/// The server has the save and answers too late. The row says that
/// its end is not known, and says it once the answer has come.
fn unheard(host: &Host, tui: &mut Tui, server: &AtomicU8, save: &str) {
    server.store(GETS, Ordering::SeqCst);
    unknown(host, tui, server, save);
}

fn unknown(host: &Host, tui: &mut Tui, server: &AtomicU8, save: &str) {
    typed(tui, save);
    let shown = tui.frame(80, 24).unwrap().status;
    let word = "not known whether \"file\" was written: \
                the server does not answer yet";
    assert!(shown.contains(word), "{save} {shown}");
    assert_eq!(server.load(Ordering::SeqCst), SILENT);
    turns(host, tui);
}

#[test]
fn a_save_without_an_answer_is_followed_to_its_end() {
    let (rig, ()) = beside_silence("lost-save", b"abcd\n", |host, tui, at| {
        for save in [":w<CR>", ":wq<CR>", ":wa<CR>", ":w!<CR>"] {
            typed(tui, "x");
            turns(host, tui);
            unheard(host, tui, at, save);
            at.store(SPEAKS, Ordering::SeqCst);
            written(host, tui);
            let shown = tui.frame(80, 24).unwrap().status;
            assert!(!shown.contains("[+]"), "{save} {shown}");
        }
    });
    assert_eq!(rig.disk("file"), b"\n");
}

/// The person types on and saves again before the first save has ended.
#[test]
fn a_save_behind_one_without_an_answer_is_not_a_stranger_to_it() {
    let (rig, ()) = beside_silence("two-saves", b"abc\n", |host, tui, at| {
        typed(tui, "x");
        turns(host, tui);
        unheard(host, tui, at, ":w<CR>");
        typed(tui, "<Esc>x:w<CR>");
        let word = "The last save is still finishing";
        assert!(tui.frame(80, 24).unwrap().lines.join("").contains(word));
        at.store(SPEAKS, Ordering::SeqCst);
        // The word on the first save comes first, and `x` stays a change.
        written(host, tui);
        typed(tui, "<Esc>:w<CR>");
        let end = Instant::now() + DISK_WAIT;
        while tui.frame(80, 24).unwrap().status.contains("[+]") {
            assert!(Instant::now() < end, "the second save never ended");
            turn(host, tui);
        }
    });
    assert_eq!(rig.disk("file"), b"c\n");
}

/// What is typed behind the save is not in the file, and stays a change.
#[test]
fn a_late_word_is_about_the_text_that_was_saved() {
    let (rig, ()) = beside_silence("lost-text", b"abc\n", |host, tui, at| {
        typed(tui, "x");
        turns(host, tui);
        unheard(host, tui, at, ":w<CR>");
        typed(tui, "<Esc>x");
        typed(tui, ":w other<CR>");
        let shown = tui.frame(80, 24).unwrap().status;
        let word = "not written: \"other\": the server does not answer";
        assert!(shown.contains(word), "{shown}");
        typed(tui, "<Esc>:<Esc>");
        at.store(SPEAKS, Ordering::SeqCst);
        save_ends(host, tui);
        let shown = tui.frame(80, 24).unwrap();
        assert!(shown.status.contains("[+]"), "{}", shown.status);
        assert_eq!(shown.lines[0].trim(), "c");
        assert!(!shown.status.contains("still finishing"));
    });
    assert_eq!(rig.disk("file"), b"bc\n");
}

/// The word on the save may never come.
#[test]
fn a_forced_quit_leaves_a_save_without_an_answer() {
    beside_silence("lost-quit", b"abc\n", |host, tui, at| {
        typed(tui, "x");
        turns(host, tui);
        unheard(host, tui, at, ":w<CR>");
        typed(tui, ":w<CR>");
        let shown = tui.frame(80, 24).unwrap().status;
        assert!(shown.contains("still finishing"), "{shown}");
        let begun = Instant::now();
        let step = typed(tui, "<Esc>:q!<CR>");
        assert_eq!(step, reovim_client_tui::Step::Quit(0));
        assert!(begun.elapsed() < Duration::from_secs(1), "the quit waited");
    });
}

#[test]
fn a_late_word_leaves_a_newer_message_where_it_is() {
    let (rig, ()) = beside_silence("lost-row", b"abc\n", |host, tui, at| {
        typed(tui, "x");
        turns(host, tui);
        unheard(host, tui, at, ":w<CR>");
        typed(tui, "<Esc>:nosuch<CR>");
        at.store(SPEAKS, Ordering::SeqCst);
        let end = Instant::now() + DISK_WAIT;
        while tui.frame(80, 24).unwrap().status.contains("[+]") {
            assert!(Instant::now() < end, "still changed");
            turn(host, tui);
        }
        turns(host, tui);
        let shown = tui.frame(80, 24).unwrap().lines.join("");
        assert!(shown.contains("nosuch"), "{shown}");
    });
    assert_eq!(rig.disk("file"), b"bc\n");
}

#[test]
fn lines_without_an_answer_are_followed_to_their_end() {
    let (rig, ()) = beside_silence("lost-lines", b"a\nb\n", |host, tui, at| {
        unheard(host, tui, at, ":1,1w!<CR>");
        at.store(SPEAKS, Ordering::SeqCst);
        written(host, tui);
    });
    assert_eq!(rig.disk("file"), b"a\n");
}

/// The server makes the empty file later. It is this editor's own.
#[test]
fn a_new_file_without_an_answer_is_no_strangers() {
    let (rig, ()) = beside_silence("lost-new", b"a\n", |host, tui, at| {
        typed(tui, ":e fresh<CR>ihe<Esc>");
        turns(host, tui);
        at.store(GETS, Ordering::SeqCst);
        typed(tui, ":w<CR>");
        let shown = tui.frame(80, 24).unwrap().status;
        let word = "not written: \"fresh\": the server does not answer";
        assert!(shown.contains(word), "{shown}");
        at.store(SPEAKS, Ordering::SeqCst);
        turns(host, tui);
        typed(tui, "<Esc>:w<CR>");
        written(host, tui);
    });
    assert_eq!(rig.disk("fresh"), b"he\n");
}

/// A copy gets its bytes only after the answer, so it is not written.
#[test]
fn a_copy_whose_start_has_no_answer_is_not_written() {
    let (rig, ()) = beside_silence("lost-copy", b"abc\n", |host, tui, gets| {
        typed(tui, "x");
        gets.store(GETS, Ordering::SeqCst);
        typed(tui, ":w other<CR>");
        let shown = tui.frame(80, 24).unwrap().status;
        let word = "not written: \"other\": the server does not answer";
        assert!(shown.contains(word), "{shown}");
        gets.store(SPEAKS, Ordering::SeqCst);
        typed(tui, "<Esc>");
        turns(host, tui);
        typed(tui, ":w other<CR>");
        written(host, tui);
    });
    assert_eq!(rig.disk("other"), b"bc\n");
}

/// The server is heard and falls silent at once, and speaks again only
/// after the key: an edit that waited for its answer would never end.
#[test]
fn a_key_waits_for_nothing_as_the_server_falls_silent() {
    let (rig, ()) = beside_silence("sudden", b"abc\n", |host, tui, silent| {
        typed(tui, ":mount hex<CR>10l");
        for key in ["r6", "r5"].repeat(20) {
            // The server is heard now, unless the machine is that busy.
            let _ = ops::children(&host.own(), Rd(0));
            silent.store(SILENT, Ordering::SeqCst);
            typed(tui, key);
            turn(host, tui);
            silent.store(SPEAKS, Ordering::SeqCst);
            typed(tui, ":<Esc>");
            (0..5).for_each(|_| turn(host, tui));
        }
        typed(tui, ":w<CR>");
        written(host, tui);
    });
    assert_eq!(rig.disk("file"), b"Qbc\n");
}

/// A copy of a mounted view reads the Buffer behind it, which has the
/// newest edit only once that has arrived.
#[test]
fn a_copy_waits_for_the_edit_that_is_on_its_way() {
    let save = (":w! there<CR>", "there");
    let disk =
        late_as("silent-copy", b"xa\nb\nc\n", ":mount hex<CR>10l", "r6", save);
    assert_eq!(disk, b"ha\nb\nc\n");
}

/// A window on `other`, which is behind an edit of another Client and has
/// one of its own. `file` is changed too.
fn behind(host: &Host, tui: &mut Tui, server: &AtomicU8) {
    typed(tui, ":w other<CR>");
    written(host, tui);
    typed(tui, "x:e other<CR>");
    turns(host, tui);
    server.store(SILENT, Ordering::SeqCst);
    typed(tui, "rB");
    server.store(PEERS, Ordering::SeqCst);
    turns(host, tui);
    let shown = tui.frame(80, 24).unwrap().status;
    assert!(shown.contains("W12"), "{shown}");
}

/// No save of the window behind starts while another has no answer. The
/// forced one asks for nothing then, and later goes over the edit that W12
/// has told of.
#[test]
fn a_window_behind_saves_nothing_while_another_save_waits() {
    let (rig, ()) = beside_silence("behind-save", b"abc\n", |host, tui, at| {
        behind(host, tui, at);
        unheard(host, tui, at, ":wa<CR>");
        let waits = "The last save is still finishing";
        for (save, word) in [
            (":w", waits),
            (":w!", waits),
            (":wa", waits),
            (":wa!", waits),
            (":wq", waits),
            (":wq!", waits),
            (":q", "E37: No write since last change"),
        ] {
            let step = typed(tui, &format!("<Esc>{save}<CR>"));
            assert_ne!(step, reovim_client_tui::Step::Quit(0), "{save}");
            let shown = tui.frame(80, 24).unwrap();
            assert!(shown.status.contains(word), "{save} {}", shown.status);
            assert_eq!(shown.lines[0].trim(), "Bbc", "{save}");
        }
        at.store(SPEAKS, Ordering::SeqCst);
        save_ends(host, tui);
        let over = "written over edits elsewhere: u shows them";
        for (keys, word, line) in [
            ("", "W12: ", "Bbc"),
            (":w<CR>", "W12: ", "Bbc"),
            (":w!<CR>", over, "Bbc"),
            ("u", "", "PEER abc"),
        ] {
            typed(tui, keys);
            save_ends(host, tui);
            let shown = tui.frame(80, 24).unwrap();
            assert!(shown.status.contains(word), "{keys} {}", shown.status);
            assert_eq!(shown.lines[0].trim(), line, "{keys}");
        }
    });
    assert_eq!(rig.disk("file"), b"bc\n");
    assert_eq!(rig.disk("other"), b"Bbc\n");
}

#[path = "forced_tests.rs"]
mod forced;

#[path = "own_tests.rs"]
mod own;

#[path = "upstream_tests.rs"]
mod upstream;
