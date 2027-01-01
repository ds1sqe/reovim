//! Writer wakes in the standalone Server and the bare editor.

use super::*;
use reovim_client::Client;
use reovim_kernel_interface::{Caller, Rd};
use reovim_rig::{DISK_WAIT, DISK_WAIT_MS, Rig};
use reovim_sdk::{decode, encode, store};
use reovim_text_api::{bytes, open, publish};
use std::fs::File;
use std::os::unix::fs::FileExt;
use std::path::Path;

fn ready(kernel: &Kernel, caller: Caller, sequence: &mut u64, op: Op) -> Out {
    *sequence += 1;
    match kernel.submit(caller, *sequence, op) {
        Reply::Ready(Ok(out)) => out,
        other => panic!("expected Ready(Ok), got {other:?}"),
    }
}

#[test]
fn a_booted_fs_wakes_the_loop_when_its_writer_takes_a_part() {
    let root = std::env::temp_dir()
        .join(format!("reovim-boot-wake-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("f"), b"before").unwrap();
    let (sender, mut waiting) = wake::pair().unwrap();
    let (kernel, _modules) = boot(root.to_str().unwrap(), &[], Some(&sender))
        .unwrap_or_else(|error| panic!("{error}"));
    let caller = kernel.caller_new();
    let mut seq = 0;
    let mut rd = ROOT;
    for name in ["module", "fs", "root", "f"] {
        let op = Op::Lookup { rd, name: name.into() };
        let Out::Rd(next) = ready(&kernel, caller, &mut seq, op) else {
            panic!("lookup {name}");
        };
        rd = next;
    }
    let Out::Handle(h) = ready(
        &kernel,
        caller,
        &mut seq,
        Op::Open { rd, rights: Rights::WRITE },
    ) else {
        panic!("open");
    };
    let Out::Bytes(wire) = ready(
        &kernel,
        caller,
        &mut seq,
        Op::Call {
            h,
            api: store::staging::hash(),
            method: 0,
            input: encode(&6_u64),
        },
    ) else {
        panic!("stage");
    };
    let job: Rd = decode(&wire).unwrap();
    let Out::Handle(held) = ready(
        &kernel,
        caller,
        &mut seq,
        Op::Open { rd: job, rights: Rights::READ | Rights::WRITE },
    ) else {
        panic!("open job");
    };
    ready(
        &kernel,
        caller,
        &mut seq,
        Op::Write { h: held, at: 0, bytes: b"abc".to_vec() },
    );
    assert!(
        waiting.wait(DISK_WAIT_MS).unwrap(),
        "the writer took a part unheard"
    );
}

fn start_write(client: &mut Client, source: &str, marker: u8) {
    let file = client.resolve(source).unwrap();
    let opener = client.resolve("/module/text/open").unwrap();
    let h = client.open(opener, Rights::WRITE).unwrap();
    let buffer = open::Call(client.tree(), h).open(file).unwrap();
    let h = client.open(buffer, Rights::READ | Rights::WRITE).unwrap();
    let expected = bytes::Call(client.tree(), h).snapshot().unwrap().revision;
    let revision = bytes::Call(client.tree(), h)
        .replace(bytes::Replace {
            expected,
            edits: vec![bytes::Edit { at: 0, len: 1, bytes: vec![marker] }],
        })
        .unwrap();
    let job = publish::Call(client.tree(), h).start_save(revision).unwrap();
    client.open(job, Rights::READ).unwrap();
}

fn wait_for_byte(file: &Path, expected: u8) {
    let deadline = Instant::now() + DISK_WAIT;
    let mut byte = [0];
    while File::open(file).and_then(|f| f.read_exact_at(&mut byte, 0)).is_err()
        || byte != [expected]
    {
        assert!(Instant::now() < deadline, "no edited byte in {file:?}");
        thread::yield_now();
    }
}

/// A Client of the editor starting at `socket`. The name appears before the
/// editor listens, so only a connect that succeeds says it is there.
fn first_client(socket: &str) -> Client {
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        let credential = b"tui:attached".to_vec();
        match crate::remote::Remote::client(socket, credential, None) {
            Ok(client) => return client,
            Err(crate::Fail::Host(_)) if Instant::now() < end => {
                thread::yield_now();
            }
            Err(error) => panic!("no client on {socket}: {error}"),
        }
    }
}

#[test]
fn bare_editor_writes_for_a_quiet_attached_client() {
    use crate::tui::history_tests::{CHILD, SOCKET, Session};
    if let Ok(socket) = std::env::var(SOCKET)
        && std::env::var_os(CHILD).is_some()
    {
        crate::tui::bare((&socket, None), None, &[], None, &[])
            .unwrap_or_else(|error| panic!("{error}"));
        return;
    }
    let rig = Rig::new("attached-save");
    let path = rig.dir().join("file");
    File::create(&path).unwrap().set_len((64 << 20) + 1).unwrap();
    let socket = rig.dir().join("s");
    let session = Session(format!("save-{}", std::process::id()));
    let dir = rig.dir().display();
    session.run(&[
        "-f",
        "/dev/null",
        "new-session",
        "-d",
        "-c",
        rig.dir().to_str().unwrap(),
        "-e",
        &format!("{CHILD}=1"),
        "-e",
        &format!("{SOCKET}={}", socket.display()),
        "-e",
        &format!("XDG_CONFIG_HOME={dir}/config"),
        "-e",
        &format!("XDG_DATA_HOME={dir}/data"),
        "-e",
        &format!("XDG_CACHE_HOME={dir}/cache"),
        std::env::current_exe().unwrap().to_str().unwrap(),
        "--exact",
        "server::wake_tests::bare_editor_writes_for_a_quiet_attached_client",
        "--nocapture",
    ]);
    let mut client = first_client(socket.to_str().unwrap());
    start_write(&mut client, &format!("/module/fs/root{}", path.display()), 42);
    wait_for_byte(&path, 42);
}

#[test]
fn an_idle_server_waits_but_queued_work_needs_no_new_wake() {
    let kernel = Kernel::new(clock::now, heap, Limits::default());
    let (inbound, mut links) = super::tests::mailbox(1, &kernel);
    let (sender, mut waiting) = wake::pair().unwrap();
    sender.notify().unwrap();
    links.wait_for_work(&kernel, &mut waiting).unwrap();
    assert!(!waiting.wait(0).unwrap(), "idle turn skipped the wait");

    inbound.try_send(Inbound::WorkerReady).unwrap();
    sender.notify().unwrap();
    links.wait_for_work(&kernel, &mut waiting).unwrap();
    assert!(waiting.wait(0).unwrap(), "queued work waited for a wake");
    assert!(links.step(&kernel, Some(Duration::ZERO)));
}

#[test]
fn one_turn_advances_both_clients_paged_writes() {
    let rig = Rig::new("two-writers");
    let (sender, mut waiting) = wake::pair().unwrap();
    let (kernel, saves) = boot(rig.dir().to_str().unwrap(), &[], Some(&sender))
        .unwrap_or_else(|error| panic!("{error}"));
    let mut first = crate::local::Local::client(&kernel, None).unwrap();
    let mut second = crate::local::Local::client(&kernel, None).unwrap();
    for name in ["a", "b"] {
        File::create(rig.dir().join(name))
            .unwrap()
            .set_len((64 << 20) + 1)
            .unwrap();
    }
    start_write(&mut first, "/module/fs/root/a", 41);
    start_write(&mut second, "/module/fs/root/b", 42);
    pump_saves(&kernel, saves.as_ref()).unwrap();

    // Checking the final files alone would also accept serial writes.
    let deadline = Instant::now() + DISK_WAIT;
    let staged = |name: &str| loop {
        if let Some(path) = rig.staged(name) {
            break path;
        }
        assert!(Instant::now() < deadline, "no stage for {name}");
        thread::yield_now();
    };
    let first_copy = staged("a");
    let second_copy = staged("b");
    wait_for_byte(&first_copy, 41);
    wait_for_byte(&second_copy, 42);
    let a = rig.dir().join("a");
    let b = rig.dir().join("b");
    let deadline = Instant::now() + DISK_WAIT;
    while first_copy.exists() || second_copy.exists() {
        assert!(Instant::now() < deadline, "writes did not finish");
        assert!(waiting.wait(DISK_WAIT_MS).unwrap());
        pump_saves(&kernel, saves.as_ref()).unwrap();
    }
    wait_for_byte(&a, 41);
    wait_for_byte(&b, 42);
}
