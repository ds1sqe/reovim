//! A held committed reply cannot stop local input or duplicate on reconnect.

use super::*;
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;

use crate::tui::history_tests::{ARTIFACTS, CHILD, SOCKET, Session, launch};
use reovim_client::{Calls, Clip, Host};
use reovim_client_api::draft;
use reovim_client_tui::Tui;
use reovim_host::term;
use reovim_kernel_interface::wire::{self, Message};
use reovim_rig::{Rig, opened, typed};
use reovim_sdk::{decode, ops};
use reovim_text_api::{SAVE_STATUS_BYTES, history, publish, text};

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
    let end = Instant::now() + Duration::from_secs(10);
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
            ))) if api == text::hash())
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
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        assert!(Instant::now() < end, "held editor did not settle");
        host.poll_owned();
        host.serve();
        let event = term::poll(1).unwrap();
        let escaped = matches!(event, Some(term::Event::Key(term::Key::Esc)));
        crate::tui::history_tests::key(&mut tui, &mut admitted, event);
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
