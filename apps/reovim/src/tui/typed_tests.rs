//! Keys typed in one burst, faster than the editor can answer.

use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use reovim_client::{Calls, Rights};
use reovim_client_api::buffers;
use reovim_host::term;
use reovim_rig::{SaveSource, typed};
use reovim_sdk::{cell, ops, walk::ROOT};

use super::history_tests::{
    CHILD, EditorRig, SOCKET, Session, accept, editor_rig, launch, marker,
};
use super::typed::{Behind, allowed, drop_refused, drop_unchanged};
use super::{Ahead, Editor, Fail, Step, save_stop};

const TEST: &str =
    "tui::typed_tests::a_burst_behind_a_save_reaches_ctrl_c_or_is_dropped";
const BURST: usize = 5000;
/// What the terminal can hold for an editor that reads nothing.
const HELD: usize = 1000;

#[test]
fn a_burst_behind_a_save_reaches_ctrl_c_or_is_dropped() {
    if std::env::var_os(CHILD).is_some() {
        child();
        return;
    }
    let root = PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tmp/tcx/08-t2"
    ));
    let artifacts = root.join("typed-pty");
    std::fs::create_dir_all(&artifacts).unwrap();
    let socket = root.join(format!("typed-{}.sock", std::process::id()));
    let listener = UnixListener::bind(&socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    let session = Session(format!("reovim-typed-{}", std::process::id()));
    launch(&session, &socket, &artifacts, TEST);
    let mut control = accept(&listener);
    control.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    let burst = "j".repeat(BURST);
    marker(&mut control, b'S');
    let keys = format!("{burst}\u{3}k");
    session.run(&["send-keys", "-t", "history", "-l", "--", &keys]);
    marker(&mut control, b'R');
    session.run(&["send-keys", "-t", "history", "-l", "--", &burst[..HELD]]);
    control.write_all(b"R").unwrap();
    marker(&mut control, b'K');
    session.run(&["send-keys", "-t", "history", "k"]);
    marker(&mut control, b'D');
    std::fs::remove_file(socket).unwrap();
}

/// Whoever started the editor learns whether the file was written.
#[test]
fn a_let_go_save_that_fails_after_the_exit_gives_a_line_and_code_1() {
    let name = "not written: \"module/slow/file\": E212: ";
    for result in [Ok(()), Err(reovim_kernel_interface::Error::Denied)] {
        let mut app = editor_rig("typed-exit");
        let source = slow_file(&app);
        typed(&mut app.tui, ":b1<CR>ix<Esc>:w<CR><C-c>");
        assert_eq!(typed(&mut app.tui, ":qa!<CR>"), Step::Quit(0));
        source.complete(result);
        let mut terminal = Vec::new();
        let leave = || Ok(());
        let left = super::finish_terminal(
            &app.host,
            &app.editor,
            None,
            Ok(0),
            leave,
            &mut terminal,
        );
        match left {
            Ok(code) => assert_eq!((code, result), (0, Ok(()))),
            Err(Fail::Typed(1, line)) if result.is_err() => {
                assert!(line.starts_with(name), "{line}");
            }
            Err(other) => panic!("{other}"),
        }
        assert_eq!(terminal, b"");
    }
}

fn child() {
    let mut control =
        UnixStream::connect(std::env::var_os(SOCKET).unwrap()).unwrap();
    term::enter().unwrap();
    stopped(&mut control);
    refused(&mut control);
    term::leave().unwrap();
    control.write_all(b"D").unwrap();
}

/// The first event of a burst, or a failure when none comes.
fn first() -> term::Event {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        assert!(Instant::now() < end, "no input");
        if let Some(event @ term::Event::Key(_)) = term::poll(5).unwrap() {
            return event;
        }
    }
}

fn stopped(control: &mut UnixStream) {
    let mut app = editor_rig("typed-stop");
    // The disk under this file never answers, so the save stays.
    let _source = slow_file(&app);
    typed(&mut app.tui, ":b1<CR>ix<Esc>:w<CR>");
    assert!(app.editor.save_awaited());
    while app.editor.input_room() {
        typed(&mut app.tui, "j");
    }
    let mut ahead = Ahead::from([term::Event::Resize]);
    assert_eq!(stop(&mut ahead, &app.editor), None);
    control.write_all(b"S").unwrap();
    let end = Instant::now() + Duration::from_secs(30);
    let event = loop {
        assert!(Instant::now() < end, "Ctrl-C stayed behind {}", ahead.len());
        if let Some(event) = stop(&mut ahead, &app.editor) {
            break event;
        }
    };
    assert_eq!(event, term::Event::Key(term::Key::Ctrl('c')));
    assert_eq!(ahead, [term::Event::Resize], "only the keys go");
    typed(&mut app.tui, "<C-c>");
    assert!(!app.editor.save_awaited());
    assert!(app.editor.input_room());
    assert_eq!(first(), term::Event::Key(term::Key::Char('k')));
}

fn slow_file(app: &EditorRig) -> Rc<SaveSource> {
    let source = SaveSource::new(b"slow\n");
    app.rig.load("slow", source.booted()).unwrap();
    let ctx = app.host.own();
    let mut caller = &ctx as &dyn Calls;
    let list = cell::resolve(&ctx, ROOT, "/self/dev/buffers").unwrap();
    let held = ctx.open(list, Rights::WRITE).unwrap();
    let file = cell::resolve(&ctx, ROOT, "/module/slow/file").unwrap();
    buffers::Call(&mut caller, held).open(file).unwrap();
    ops::close(&ctx, held).unwrap();
    source
}

fn stop(ahead: &mut Ahead, editor: &Editor) -> Option<term::Event> {
    save_stop(ahead, editor).unwrap_or_else(|error| panic!("{error}"))
}

fn refused(control: &mut UnixStream) {
    let mut app = editor_rig("typed-refused");
    app.rig.file("taken", b"theirs\n");
    control.write_all(b"R").unwrap();
    control.read_exact(&mut [0]).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let mut ahead = Ahead::from([first()]);
    let drop = |ahead: &mut Ahead| {
        drop_refused(ahead, &Behind::default(), &app.editor)
            .unwrap_or_else(|error| panic!("{error}"));
    };
    drop(&mut ahead);
    assert_eq!(ahead.len(), 1, "nothing was refused yet");
    ahead.push_back(term::Event::Resize);
    typed(&mut app.tui, ":w taken<CR>");
    drop(&mut ahead);
    assert_eq!(ahead, [term::Event::Resize]);
    assert_eq!(term::poll(20).unwrap(), None);
    // The editor has seen none of them, and still awaits an Esc.
    assert!(!matches!(typed(&mut app.tui, ":q!<CR>"), Step::Quit(_)));
    let pointer = |action| {
        let (row, col, button, modifiers) = (1, 1, 1, 0);
        let (dy, dx) = (0, 0);
        Some(term::Pointer { row, col, action, button, modifiers, dy, dx })
    };
    let runs = |action| allowed(pointer(action), &app.editor).is_some();
    assert_eq!((runs(1), runs(3)), (false, true), "a click, the wheel");
    typed(&mut app.tui, "<Esc>");
    assert!(runs(1));
    // Of a paste the editor sees nothing either.
    typed(&mut app.tui, ":w taken<CR>");
    let paste = term::Paste::new(b"x".to_vec());
    let mut pasted = Ahead::from([term::Event::Paste(paste)]);
    drop(&mut pasted);
    assert_eq!((pasted.len(), runs(1)), (0, false));
    typed(&mut app.tui, "<Esc>");
    // A step that changes the screen leaves it to the frame. No frame
    // comes after one that does not.
    typed(&mut app.tui, ":w taken<CR>");
    let mut keys = Ahead::from([term::Event::Key(term::Key::Char('k'))]);
    for (step, left) in [(Step::Changed, 1), (Step::Same, 0)] {
        let behind = Behind::default();
        let step = drop_unchanged(step, &mut keys, &behind, &app.editor);
        assert!(step.is_ok());
        assert_eq!(keys.len(), left);
    }
    typed(&mut app.tui, "<Esc>");
    // The refusal is on the screen now. A key may answer it at once.
    control.write_all(b"K").unwrap();
    std::thread::sleep(Duration::from_millis(300));
    drop(&mut ahead);
    assert_eq!(first(), term::Event::Key(term::Key::Char('k')));
}
