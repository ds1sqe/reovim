//! Unsaved text of another Client: who is asked before it goes.

mod common;

use std::rc::Rc;

use common::completed;
use reovim_client::Host;
use reovim_client::dev::{Clip, Table};
use reovim_client_tui::{Step, Tui};
use reovim_kernel_interface::Error;
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, SaveSource, opened, said, status, typed};
use reovim_sdk::{cell, ops, walk::ROOT};

const E37: &str = "E37: No write since last change by another Client: ";
const DISK: &[u8] = b"abc\n";
const THEIRS: &[u8] = b"PEER\nabc\n";

struct Vi {
    host: Rc<Host>,
    editor: Rc<Editor>,
    tui: Tui,
}

impl Vi {
    fn open(rig: &Rig, name: &str) -> Self {
        let host = rig.utilities();
        let editor = Editor::new();
        let held = editor.clone();
        let table: Table =
            Box::new(move |_| Some((String::from("vim"), held.booted())));
        let name = Some(name).filter(|name| !name.is_empty());
        let mut tui =
            opened(&host, table, Clip::none(), "", name, None).unwrap();
        tui.frame(80, 24).unwrap();
        Self { host, editor, tui }
    }

    fn go(&mut self, keys: &str) -> Step {
        completed(&self.host, &mut self.tui, keys)
    }

    /// E37 for `files`, and the editor stays.
    fn asked(&mut self, keys: &str, files: &str) {
        assert_ne!(self.go(keys), Step::Quit(0), "{keys}");
        let row = said(&mut self.tui);
        assert_eq!(row, format!("{E37}{files} (add ! to override)"), "{keys}");
    }
}

/// The first Client on `a`, and a second that typed there and did not
/// save. The first looks at the text where `reads`.
fn two(rig: &Rig, reads: bool, server: bool) -> (Vi, Vi) {
    rig.file("a", DISK);
    rig.file("b", b"ghi\n");
    let (mut vi, mut peer) = (Vi::open(rig, "a"), Vi::open(rig, "a"));
    vi.editor.runs_server(server);
    peer.go("ggOPEER<Esc>");
    if reads {
        vi.go(":e<CR>");
        assert_eq!(vi.editor.text().as_bytes(), THEIRS);
    }
    (vi, peer)
}

const LEAVE: [&str; 3] = [":q<CR>", ":qa<CR>", ":e b<CR>:q<CR>"];

#[test]
fn a_reader_leaves_unasked_while_another_client_holds_the_text() {
    for reads in [true, false] {
        for keys in LEAVE {
            let rig = Rig::new("holder-lives");
            let (mut vi, _peer) = two(&rig, reads, false);
            assert_eq!(vi.go(keys), Step::Quit(0), "{keys} {reads}");
            assert_eq!(rig.disk("a"), DISK);
        }
    }
}

#[test]
fn whoever_is_left_with_the_text_is_asked() {
    for (reads, server) in [(true, false), (false, false), (true, true)] {
        for keys in LEAVE {
            let rig = Rig::new("holder-gone");
            let (mut vi, _peer) = two(&rig, reads, server);
            rig.end(1);
            vi.asked(keys, "\"a\"");
            assert_eq!(vi.go(":q!<CR>"), Step::Quit(0), "{keys}");
            assert_eq!(rig.disk("a"), DISK);
        }
    }
}

#[test]
fn the_editor_that_runs_the_server_is_asked_for_every_client() {
    for reads in [true, false] {
        for keys in LEAVE {
            let rig = Rig::new("holder-server");
            let (mut vi, mut peer) = two(&rig, reads, true);
            // Files this editor never had open, one of them new.
            peer.go(":e b<CR>GoB<Esc>:e fresh<CR>iF<Esc>");
            vi.asked(keys, "\"a\", \"b\", \"fresh\"");
            peer.go(":w<CR>:e a<CR>:w<CR>:e b<CR>");
            vi.asked(":q<CR>", "\"b\"");
            peer.go(":w<CR>");
            assert_eq!(vi.go(":q<CR>"), Step::Quit(0), "{keys}");
        }
    }
}

#[test]
fn the_writer_may_run_the_server() {
    let rig = Rig::new("holder-writer");
    let (mut vi, mut peer) = two(&rig, true, false);
    peer.editor.runs_server(true);
    assert_ne!(peer.go(":q<CR>"), Step::Quit(0));
    let own = "E37: No write since last change (add ! to override)";
    assert_eq!(said(&mut peer.tui), own);
    assert_eq!(vi.go(":q<CR>"), Step::Quit(0));
    peer.go(":w<CR>");
    assert_eq!(peer.go(":q<CR>"), Step::Quit(0));
}

#[test]
fn a_quit_that_writes_saves_the_text_that_is_shown() {
    for (server, gone) in [(false, false), (false, true), (true, false)] {
        for keys in ["ZZ", ":x<CR>", ":wq<CR>", ":wqa<CR>", ":wa<CR>:q<CR>"] {
            let rig = Rig::new("holder-writes");
            let (mut vi, _peer) = two(&rig, true, server);
            gone.then(|| rig.end(1));
            assert_eq!(vi.go(keys), Step::Quit(0), "{keys} {server} {gone}");
            assert_eq!(rig.disk("a"), THEIRS, "{keys} {server} {gone}");
        }
    }
}

/// Text that was never shown is not written unseen: it is asked for.
#[test]
fn a_quit_that_writes_asks_for_text_it_has_not_shown() {
    for keys in ["ZZ", ":x<CR>"] {
        let rig = Rig::new("holder-unseen");
        let (mut vi, _peer) = two(&rig, false, true);
        vi.asked(keys, "\"a\"");
        assert_eq!(rig.disk("a"), DISK, "{keys}");
        vi.go(":e<CR>");
        assert_eq!(vi.go(keys), Step::Quit(0));
        assert_eq!(rig.disk("a"), THEIRS, "{keys}");
    }
}

#[test]
fn a_write_says_that_it_saved_text_of_another_client() {
    const WITH: &str = "written, with another Client's changes";
    let rig = Rig::new("holder-said");
    let (mut vi, _peer) = two(&rig, true, false);
    assert!(status(&mut vi.tui).contains("[+]"), "{}", status(&mut vi.tui));
    vi.go(":w<CR>");
    assert_eq!(said(&mut vi.tui), WITH);
    assert_eq!(rig.disk("a"), THEIRS);
    vi.go("GoMINE<Esc>:w<CR>");
    assert_eq!(said(&mut vi.tui), "written");

    let rig = Rig::new("holder-said-both");
    let (mut vi, _peer) = two(&rig, true, false);
    vi.go("GoMINE<Esc>:e b<CR>GoMINE<Esc>:wa<CR>");
    assert_eq!(said(&mut vi.tui), WITH);
    assert_eq!(rig.disk("a"), b"PEER\nabc\nMINE\n");
}

#[test]
fn a_closed_file_is_asked_for_where_nobody_else_holds_it() {
    let refused = "E89: No write since last change by another Client for \
                   buffer \"a\" (add ! to override)";
    for gone in [false, true] {
        let rig = Rig::new("holder-bd");
        let (mut vi, _peer) = two(&rig, true, false);
        gone.then(|| rig.end(1));
        vi.go(":bd<CR>");
        assert_eq!(said(&mut vi.tui) == refused, gone, "{gone}");
        vi.go(":bd!<CR>:e a<CR>");
        assert_eq!(vi.editor.text().as_bytes(), THEIRS, "{gone}");
    }
}

#[test]
fn a_view_keeps_the_question_for_the_text_below_it() {
    let rig = Rig::new("holder-hex");
    rig.load("hex", reovim_module_hex::boot("")).unwrap();
    let (mut vi, _peer) = two(&rig, true, false);
    vi.go(":mount hex<CR>");
    rig.end(1);
    vi.asked(":q<CR>", "\"a\"");
}

#[test]
fn the_last_of_two_readers_is_asked() {
    let rig = Rig::new("holder-two");
    let (mut vi, _peer) = two(&rig, true, false);
    let mut third = Vi::open(&rig, "a");
    rig.end(1);
    assert_eq!(vi.go(":q<CR>"), Step::Quit(0));
    rig.end(0);
    third.asked(":q<CR>", "\"a\"");
}

/// It is on this screen only, so it may be the last copy.
#[test]
fn text_its_writer_dropped_is_asked_for_where_it_still_shows() {
    for server in [false, true] {
        let rig = Rig::new("holder-dropped");
        let (mut vi, mut peer) = two(&rig, true, server);
        peer.go(":e fresh<CR>iF<Esc>");
        assert_eq!(peer.go(":qa!<CR>"), Step::Quit(0));
        rig.end(1);
        vi.go("l");
        assert!(status(&mut vi.tui).contains("[+]"), "{server}");
        vi.asked(":q<CR>", "\"a\"");
        vi.go(":bd<CR>");
        assert!(said(&mut vi.tui).starts_with("E89"), "{server}");
        // Nothing is asked for what does not show.
        vi.go(":e!<CR>");
        assert!(!status(&mut vi.tui).contains("[+]"), "{server}");
        assert_eq!(vi.go(":q<CR>"), Step::Quit(0), "{}", said(&mut vi.tui));
        assert_eq!(rig.disk("a"), DISK);
    }
}

/// Text of another Client is asked for unless it is what the file holds.
#[test]
fn an_older_text_of_the_writer_is_asked_for_until_the_saved_one_shows() {
    let rig = Rig::new("holder-since");
    let (mut vi, mut peer) = two(&rig, true, true);
    peer.go("GoLAST<Esc>:w<CR>");
    vi.go("l");
    assert!(status(&mut vi.tui).contains("[+]"));
    vi.asked(":q<CR>", "\"a\"");
    vi.go(":e<CR>");
    assert!(!status(&mut vi.tui).contains("[+]"));
    assert_eq!(vi.go(":q<CR>"), Step::Quit(0));
}

type Ended = Result<(), Error>;

/// Two Clients on a file whose save the test ends. The second typed and
/// its `:w` runs. The first shows the text.
fn saving(server: bool) -> (Rig, Rc<SaveSource>, Vi, Vi) {
    let (rig, source, vi, mut peer) = edited(server);
    typed(&mut peer.tui, ":w<CR>");
    assert!(source.started());
    (rig, source, vi, peer)
}

/// The same before that `:w`.
fn edited(server: bool) -> (Rig, Rc<SaveSource>, Vi, Vi) {
    let rig = Rig::new(std::thread::current().name().unwrap());
    let source = SaveSource::new(DISK);
    rig.load("controlled", source.booted()).unwrap();
    rig.file("a", DISK);
    let (mut vi, mut peer) = (Vi::open(&rig, "a"), Vi::open(&rig, "a"));
    vi.editor.runs_server(server);
    let file = "/module/controlled/file";
    let file = cell::resolve(&vi.host.own(), ROOT, file).unwrap();
    let open = format!(":e rd:{}<CR>", file.0);
    peer.go(&format!("{open}ggOPEER<Esc>"));
    vi.go(&open);
    let row = said(&mut vi.tui);
    assert_eq!(vi.editor.text().as_bytes(), THEIRS, "{row}");
    (rig, source, vi, peer)
}

const FAILED: Ended = Err(Error::NoSpace);

#[test]
fn a_save_counts_as_it_ended_though_its_client_is_gone() {
    for server in [false, true] {
        let (rig, source, mut vi, _peer) = saving(server);
        rig.end(1);
        source.complete(FAILED);
        vi.go(":e<CR>");
        assert!(status(&mut vi.tui).contains("[+]"), "{server}");
        assert_ne!(vi.go(":q<CR>"), Step::Quit(0), "{server}");
        assert!(said(&mut vi.tui).starts_with("E37"), "{server}");

        let (rig, source, mut vi, _peer) = saving(server);
        rig.end(1);
        source.complete(Ok(()));
        rig.pump_saves();
        assert!(status(&mut vi.tui).contains("[+]"), "{server}");
        vi.go(":e<CR>");
        assert!(!status(&mut vi.tui).contains("[+]"), "{server}");
        assert_eq!(vi.go(":q<CR>"), Step::Quit(0), "{}", said(&mut vi.tui));

        // Asked at once, with the mark still there.
        let (rig, source, mut vi, _peer) = saving(server);
        rig.end(1);
        source.complete(Ok(()));
        assert_eq!(vi.go(":q<CR>"), Step::Quit(0), "{}", said(&mut vi.tui));
        assert_eq!(source.bytes(), THEIRS);
    }
}

/// Nobody waits for the save of a dead Client on a Server that stays.
#[test]
fn text_of_a_dead_client_is_asked_for_while_its_save_runs() {
    let (rig, _source, mut vi, _peer) = saving(false);
    rig.end(1);
    assert_ne!(vi.go(":q<CR>"), Step::Quit(0));
    assert!(said(&mut vi.tui).starts_with("E37"));
}

fn pending(vi: &Vi) -> String {
    let own = vi.host.own();
    let rd = cell::resolve(&own, ROOT, "/self/vim/pending").unwrap();
    String::from_utf8(ops::bytes(&own, rd).unwrap()).unwrap()
}

/// The step after the save of the other Client, dead or alive, ended.
fn waited(result: Ended, dead: bool, behind: &str) -> (Step, String) {
    let (rig, source, mut vi, _peer) = saving(true);
    dead.then(|| rig.end(1));
    assert_ne!(typed(&mut vi.tui, ":qa<CR>"), Step::Quit(0));
    assert!(vi.editor.waiting());
    assert_eq!(pending(&vi), "waiting for write, Ctrl-C stops it");
    if typed(&mut vi.tui, behind) == Step::Quit(0) {
        return (Step::Quit(0), String::new());
    }
    source.complete(result);
    let mut step = Step::Same;
    for _ in 0..8 {
        if step != Step::Quit(0) {
            step = vi.tui.tick().unwrap();
        }
    }
    assert!(!vi.editor.waiting());
    assert_eq!(vi.editor.text().as_bytes(), THEIRS);
    (step, vi.editor.message())
}

#[test]
fn an_attached_editor_does_not_wait_for_the_save_of_another_client() {
    let (_rig, _source, mut vi, _peer) = saving(false);
    assert_eq!(typed(&mut vi.tui, ":qa<CR>"), Step::Quit(0));
}

#[test]
fn the_editor_that_runs_the_server_waits_for_the_save_of_another_client() {
    for dead in [false, true] {
        assert_eq!(waited(Ok(()), dead, "x").0, Step::Quit(0), "{dead}");
        // The key behind the quit goes with it.
        let (step, message) = waited(FAILED, dead, "x");
        assert_ne!(step, Step::Quit(0), "{dead}");
        assert!(message.starts_with(E37), "{dead}: {message}");
        assert!(message.contains("/file\""), "{dead}: {message}");
        // As with an own save, a forced quit runs after a Ctrl-C.
        let forced = "<C-c>:q!<CR>";
        assert_eq!(waited(FAILED, dead, forced).0, Step::Quit(0));
    }
}

#[test]
fn ctrl_c_ends_the_wait_and_the_editor_stays() {
    let (rig, source, mut vi, _peer) = saving(true);
    assert_ne!(typed(&mut vi.tui, ":qa<CR>x"), Step::Quit(0));
    assert!(vi.editor.stops_waiting());
    typed(&mut vi.tui, "<C-c>");
    assert!(!vi.editor.stops_waiting());
    let row = said(&mut vi.tui);
    assert!(row.starts_with("Stopped waiting, still saving \""), "{row}");
    assert!(row.ends_with("/file\""), "{row}");
    typed(&mut vi.tui, "GoMINE");
    source.complete(Ok(()));
    rig.pump_saves();
    for _ in 0..8 {
        assert_ne!(vi.tui.tick().unwrap(), Step::Quit(0));
    }
    assert_ne!(typed(&mut vi.tui, "<Esc>"), Step::Quit(0));
    assert_eq!(vi.editor.text(), "PEER\nabc\nMINE\n");
    assert_eq!(source.bytes(), THEIRS);
}

/// Its own save writes their text, so nothing of it is lost.
#[test]
fn a_quit_waits_for_the_own_save_of_text_nobody_else_holds() {
    for server in [false, true] {
        let (rig, source, mut vi, _peer) = edited(server);
        rig.end(1);
        typed(&mut vi.tui, ":w<CR><C-c>");
        assert!(source.started());
        assert_ne!(typed(&mut vi.tui, ":q<CR>"), Step::Quit(0));
        assert_eq!(pending(&vi), "waiting for write, Ctrl-C stops it");
        source.complete(Ok(()));
        let ticks = (0..8).map(|_| vi.tui.tick().unwrap());
        let left = ticks.into_iter().any(|step| step == Step::Quit(0));
        assert!(left, "{server}: {}", vi.editor.message());
        assert_eq!(source.bytes(), THEIRS);
    }
}

/// Two readers of a text whose writer is gone. Each still sees the other.
fn readers(rig: &Rig) -> (Vi, Vi) {
    let (vi, _peer) = two(rig, true, false);
    let mut third = Vi::open(rig, "a");
    third.go(":e<CR>");
    assert_eq!(third.editor.text().as_bytes(), THEIRS);
    rig.end(1);
    (vi, third)
}

/// The first has passed its check and is not gone yet when the second
/// leaves: one of the two is asked.
#[test]
fn one_of_two_that_leave_at_once_is_asked() {
    let ways = [":q<CR>", ":qa<CR>", ":split<CR>:qa<CR>"];
    for (first, second) in ways.iter().zip(ways.iter().rev()) {
        let rig = Rig::new("holder-race");
        let (mut a, mut c) = readers(&rig);
        assert_eq!(a.go(first), Step::Quit(0), "{first}");
        c.asked(second, "\"a\"");
        // Also once the first is gone.
        rig.end(0);
        c.asked(":qa<CR>", "\"a\"");
        saved(&rig, &mut c);

        let rig = Rig::new("holder-race-turned");
        let (mut a, mut c) = readers(&rig);
        assert_eq!(c.go(first), Step::Quit(0), "{first}");
        a.asked(second, "\"a\"");
        saved(&rig, &mut a);
    }
}

fn saved(rig: &Rig, vi: &mut Vi) {
    assert_eq!(vi.editor.text().as_bytes(), THEIRS);
    vi.go(":w<CR>");
    assert_eq!(vi.go(":qa<CR>"), Step::Quit(0));
    assert_eq!(rig.disk("a"), THEIRS);
}

#[test]
fn a_file_is_not_closed_behind_one_that_leaves() {
    let rig = Rig::new("holder-race-bd");
    let (mut a, mut c) = readers(&rig);
    assert_eq!(a.go(":q<CR>"), Step::Quit(0));
    c.go(":bd<CR>");
    let line = said(&mut c.tui);
    assert!(line.starts_with("E89: No write since last change by"), "{line}");
    // One that closed the file, and stays, does not hold it either.
    let rig = Rig::new("holder-race-closed");
    let (mut a, mut c) = readers(&rig);
    a.go(":bd<CR>");
    c.asked(":q<CR>", "\"a\"");
}

/// Refused for `b`, it still counts among those who hold `a`.
#[test]
fn an_editor_that_stays_after_all_lets_another_one_leave() {
    let rig = Rig::new("holder-race-stays");
    let (mut vi, mut peer) = two(&rig, true, false);
    peer.go(":e b<CR>GoPEER<Esc>");
    vi.go(":e b<CR>");
    let mut third = Vi::open(&rig, "a");
    let mut fourth = Vi::open(&rig, "b");
    rig.end(1);
    assert_eq!(fourth.go(":q<CR>"), Step::Quit(0));
    vi.asked(":qa<CR>", "\"b\"");
    assert_eq!(third.go(":q<CR>"), Step::Quit(0));
    vi.asked(":qa<CR>", "\"a\", \"b\"");
}

/// Left alone with the text or not, `:wq!` goes over an edit that never
/// showed here only once W12 has told of it.
#[test]
fn a_forced_write_quit_asks_once_for_text_it_has_not_shown() {
    for last in [true, false] {
        let rig = Rig::new("holder-forced");
        let (mut vi, mut peer) = two(&rig, false, false);
        if last {
            rig.end(1);
        }
        assert_ne!(vi.go(":wq!<CR>"), Step::Quit(0), "{last}");
        let row = said(&mut vi.tui);
        assert!(row.starts_with("W12: changed in another"), "{last}: {row}");
        assert_eq!(rig.disk("a"), DISK, "{last}");
        assert_eq!(vi.go(":wq!<CR>"), Step::Quit(0), "{last}");
        assert_eq!(rig.disk("a"), DISK, "{last}");
        if !last {
            peer.go(":e!<CR>");
            assert_eq!(peer.editor.text().as_bytes(), DISK);
            peer.go("u");
            assert_eq!(peer.editor.text().as_bytes(), THEIRS);
        }
    }
}

/// What shows here is written, whoever typed it, and nothing is asked.
#[test]
fn a_forced_write_quit_saves_the_text_of_another_client_that_shows() {
    for last in [true, false] {
        let rig = Rig::new("holder-forced-shown");
        let (mut vi, _peer) = two(&rig, true, false);
        if last {
            rig.end(1);
        }
        assert_eq!(vi.go(":wq!<CR>"), Step::Quit(0), "{last}");
        assert_eq!(rig.disk("a"), THEIRS, "{last}");
    }
}

/// The row for a window that is not the active one has told of it too.
#[test]
fn a_forced_write_goes_over_an_edit_told_of_beside_the_window() {
    let rig = Rig::new("holder-forced-beside");
    rig.file("a", DISK);
    rig.file("b", b"ghi\n");
    rig.file("c", b"jkl\n");
    let mut vi = Vi::open(&rig, "a");
    vi.go("rM:e b<CR>:tabnew c<CR>");
    let mut peer = Vi::open(&rig, "a");
    peer.go("GoPEER<Esc>");
    vi.go(":bd b<CR>");
    let row = said(&mut vi.tui);
    assert_eq!(row, "W12: \"a\" changed in another Client, mine kept");
    assert_eq!(vi.go(":wqa!<CR>"), Step::Quit(0), "{}", said(&mut vi.tui));
    assert_eq!(rig.disk("a"), b"Mbc\n");
}

/// A view has a handle of its own on the text, which goes along.
#[test]
fn an_editor_with_a_view_of_the_text_is_one_holder() {
    for first in [true, false] {
        let rig = Rig::new("holder-race-hex");
        rig.load("hex", reovim_module_hex::boot("")).unwrap();
        let (mut a, mut c) = readers(&rig);
        a.go(":mount hex<CR>");
        let (one, two) =
            if first { (&mut a, &mut c) } else { (&mut c, &mut a) };
        assert_eq!(one.go(":qa<CR>"), Step::Quit(0), "{first}");
        two.asked(":qa<CR>", "\"a\"");
    }
}
