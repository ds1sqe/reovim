//! Large files opened one after another: the hidden ones that are saved
//! make way for the next, and what is not saved stays.

mod common;

use common::one;
use reovim_client_api::windows::FULL;
use reovim_kernel_interface::Calls;
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, lines, opened, said, typed};
use reovim_sdk::{cell, ops, walk::ROOT};

const MIB: usize = 1 << 20;

struct Scene {
    rig: Rig,
    host: std::rc::Rc<reovim_client::Host>,
    editor: std::rc::Rc<Editor>,
    tui: reovim_client_tui::Tui,
}

impl Scene {
    /// `count` files `f0`, `f1`.. of 4 MiB beside a small `a`, which is
    /// shown. There is room for four of them and `a`.
    fn new(name: &str, count: usize) -> Self {
        let rig = Rig::holding(name, 18 * MIB);
        rig.load("hex", reovim_module_hex::boot("")).unwrap();
        rig.file("a", b"abc\n");
        let row = [b'.'; 63].into_iter().chain(*b"\n");
        let mut text: Vec<u8> = row.cycle().take(4 * MIB).collect();
        for i in 0..count {
            text[0] = b'0' + u8::try_from(i).unwrap();
            rig.file(&format!("f{i}"), &text);
        }
        let host = rig.utilities();
        let editor = Editor::new();
        let clip = rig.clipping();
        let table = one(editor.clone());
        let mut tui = opened(&host, table, clip, "", Some("a"), None).unwrap();
        tui.frame(80, 24).unwrap();
        Self { rig, host, editor, tui }
    }

    fn go(&mut self, keys: &str) {
        typed(&mut self.tui, keys);
        reovim_rig::finish_write(&self.host, &mut self.tui);
    }

    /// The first five bytes shown.
    fn start(&self) -> String {
        self.editor.text().chars().take(5).collect()
    }

    /// The files the Client has open, by name.
    fn listed(&self) -> Vec<String> {
        let own = self.host.own();
        let ctx: &dyn Calls = &own;
        let list = cell::resolve(ctx, ROOT, "/self/dev/buffers").unwrap();
        let name = |draft| {
            let source = ops::lookup(ctx, draft, "source").unwrap();
            let source = ops::bytes(ctx, source).unwrap();
            let source = reovim_sdk::decode(&source).unwrap();
            ops::info(ctx, source).unwrap().name.unwrap()
        };
        ops::children(ctx, list).unwrap().into_iter().map(name).collect()
    }

    fn log(&self) -> String {
        let own = self.host.own();
        let log = cell::resolve(&own, ROOT, "/sys/log").unwrap();
        let log = ops::bytes(&own, log).unwrap();
        String::from_utf8_lossy(&log).into_owned()
    }
}

#[test]
fn hidden_saved_files_make_way_for_the_next_one() {
    let mut s = Scene::new("room-next", 7);
    s.go("x:w<CR>:e f0<CR>dGiX<Esc>:e f1<CR>");
    for i in 2..7 {
        s.go(&format!(":e f{i}<CR>"));
        assert_eq!(s.start(), format!("{i}...."), "{}", s.log());
    }
    // `f0` has an edit that is not saved, and `a` gives too little.
    assert_eq!(s.listed(), ["a", "f0", "f4", "f5", "f6"]);
    assert!(s.log().contains("closed f1 to make room"));
    s.go(":e f0<CR>");
    assert_eq!(s.start(), "X");
    s.go(":e f1<CR>");
    assert_eq!(s.start(), "1....");
    s.go(":e a<CR>");
    assert_eq!(s.start(), "bc\n");
    s.go("u");
    assert_eq!(s.start(), "abc\n", "a kept its undo");
}

/// The file seen last goes last, however early it was opened.
#[test]
fn the_longest_unseen_file_goes_first() {
    let mut s = Scene::new("room-unseen", 5);
    s.go(":e f0<CR>:e f1<CR>:e f2<CR>:e f0<CR>:e f3<CR>:e f4<CR>");
    assert_eq!(s.start(), "4....");
    assert_eq!(s.listed(), ["a", "f0", "f2", "f3", "f4"]);
}

#[test]
fn a_closed_file_gives_its_room_back() {
    let mut s = Scene::new("room-bd", 5);
    for i in 0..5 {
        s.go(&format!(":e f{i}<CR>"));
        assert_eq!(s.start(), format!("{i}...."), "{}", s.log());
        s.go(":bd<CR>");
        assert_eq!(s.listed(), ["a"]);
    }
    assert!(!s.log().contains("room"), "{}", s.log());
}

/// A file shown by a view of it is in no window itself, and stays.
#[test]
fn a_file_under_a_mounted_view_stays() {
    let mut s = Scene::new("room-mounted", 6);
    s.go(":e f0<CR>:mount hex<CR>:split f1<CR>");
    for i in 2..6 {
        s.go(&format!(":e f{i}<CR>"));
        assert_eq!(s.start(), format!("{i}...."), "{}", s.log());
    }
    assert!(s.listed().contains(&"f0".into()), "{:?}", s.listed());
    s.go("<C-w>j:umount<CR>");
    assert_eq!(s.start(), "0....", "{}", s.editor.message());
}

/// Nothing can go: the row says so in words, and saving helps.
#[test]
fn without_room_the_row_says_what_helps() {
    const FULL: &str = "too much text is open: :wa or close a window first";
    let mut s = Scene::new("room-full", 5);
    for i in 0..4 {
        s.go(&format!(":e f{i}<CR>dGiX<Esc>"));
    }
    s.go(":e f4<CR>");
    assert_eq!(s.start(), "X");
    assert!(s.log().contains(&format!("open f4: {FULL}")), "{}", s.log());
    s.go(":split f4<CR>");
    assert_eq!(said(&mut s.tui), format!("E: {FULL}"));
    assert_eq!(s.listed(), ["a", "f0", "f1", "f2", "f3"], "`a` is too little");
    assert!(!s.log().contains("to make room"), "{}", s.log());
    s.go(":wa<CR>");
    s.go(":split f4<CR>");
    assert_eq!(s.start(), "4....");
    assert_eq!(s.listed(), ["a", "f0", "f1", "f2", "f3", "f4"]);
    assert_eq!(s.rig.disk("f0"), b"X\n");
}

/// A window that closes shows its file for the last time.
#[test]
fn the_file_of_a_closed_window_was_seen_last() {
    let mut s = Scene::new("room-window", 5);
    s.go(":split f0<CR>:e f1<CR>:e f2<CR>:e f0<CR>:q<CR>");
    s.go(":e f3<CR>:e f4<CR>");
    assert_eq!(s.start(), "4....");
    assert_eq!(s.listed(), ["a", "f0", "f2", "f3", "f4"]);
}

/// Its text may be the last copy of a file that is gone. One that was only
/// read and then changed outside goes after all others.
#[test]
fn a_file_gone_stays_and_one_changed_outside_goes_last() {
    let mut s = Scene::new("room-outside", 7);
    s.go(":e f0<CR>:e f1<CR>:e f2<CR>");
    std::fs::remove_file(s.rig.dir().join("f0")).unwrap();
    s.rig.file("f1", b"theirs\n");
    for i in 3..7 {
        s.go(&format!(":e f{i}<CR>"));
        assert_eq!(s.start(), format!("{i}...."), "{}", s.log());
    }
    assert_eq!(s.listed(), ["a", "f0", "f1", "f5", "f6"]);
    s.go(":e f1<CR>");
    assert_eq!(s.start(), "theirs"[..5]);
    s.go("u");
    assert_eq!(s.start(), "1....");
}

/// Closed files that were touched give their room; one that was saved here
/// and then changed outside stays, and the row says how it helps.
#[test]
fn the_row_names_a_closed_file_that_has_to_stay() {
    const FIRST: &str = "no room: f0 changed outside, :e f0 first";
    let mut s = Scene::new("room-named", 7);
    s.go(":e f0<CR>x:w<CR>:bd<CR>");
    for i in 1..4 {
        s.go(&format!(":e f{i}<CR>:bd<CR>"));
    }
    for name in ["f1", "f2"] {
        let text = s.rig.disk(name);
        std::fs::remove_file(s.rig.dir().join(name)).unwrap();
        s.rig.file(name, &text);
    }
    s.rig.file("f0", b"theirs\n");
    s.go(":e f4<CR>:split f5<CR>:split f3<CR>");
    assert_eq!(s.start(), "3....", "{}", s.log());
    for (how, times) in [(":e f6<CR>", 1), (":split f6<CR>", 2)] {
        s.go(how);
        assert_eq!(s.log().matches(FIRST).count(), times, "{how}");
    }
    // The row shows the last line of the log.
    assert!(s.log().rfind(FIRST) > s.log().rfind("too much text"));
    s.go(":e! f0<CR>");
    assert_eq!(s.start(), "theirs"[..5], "{}", s.log());
    s.go(":e f6<CR>");
    assert_eq!(s.start(), "6....", "{}", s.log());
}

/// An open file that grew outside has room made for it as a new one
/// has, hidden or shown.
#[test]
fn a_file_that_grew_outside_is_read_again() {
    let mut s = Scene::new("room-grew", 6);
    for (i, name) in ["a", "b"].into_iter().enumerate() {
        s.rig.file("b", b"small\n");
        s.go(&format!(":e {name}<CR>:e f0<CR>:e f1<CR>:e f2<CR>:e f3<CR>"));
        if name == "b" {
            s.go(":e b<CR>");
        }
        let grown = "+".repeat(4 * MIB - i);
        s.rig.file(name, grown.as_bytes());
        s.go(&format!(":e {name}<CR>"));
        assert_eq!(s.start(), "+++++", "{}", s.log());
        s.go(":bd<CR>");
    }
}

/// A closed file that is gone from the disk, or cannot be read, stays: its
/// name still opens the text. The row says so, and it helps.
#[test]
fn the_row_names_a_closed_file_that_is_gone() {
    const GONE: &str = "no room: f0 is gone from the disk, :e f0 and :w first";
    const SHUT: &str = "no room: f0 cannot be read, :e f0 has its text";
    let mut s = Scene::new("room-gone", 6);
    s.go(":e f0<CR>:bd<CR>:e f1<CR>:split f2<CR>:split f3<CR>");
    let path = s.rig.dir().join("f0");
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    s.go(":split f4<CR>");
    assert_eq!(s.log().matches(SHUT).count(), 1, "{}", s.log());
    std::fs::remove_dir(&path).unwrap();
    s.go(":split f4<CR>");
    assert_eq!(s.log().matches(GONE).count(), 1, "{}", s.log());
    s.go(":split f0<CR>");
    assert_eq!(s.start(), "0....", "{}", s.log());
    s.go(":w<CR>:bd<CR>");
    assert!(path.is_file());
    s.go(":split f4<CR>");
    assert_eq!(s.start(), "4....", "{}", s.log());
}

/// A directory that stood in the place of a file and is gone too leaves
/// the name to the text, open or closed.
#[test]
fn the_name_of_a_file_outlives_a_directory_in_its_place() {
    for (at, way) in [":e b<CR>", ":split b<CR>", ":tabnew b<CR>"]
        .into_iter()
        .flat_map(|way| [(way, ":e b<CR>:e a<CR>"), (way, ":e b<CR>:bd<CR>")])
        .enumerate()
    {
        let mut s = Scene::new(&format!("room-place-{at}"), 0);
        s.rig.file("b", b"other\n");
        s.go(way.1);
        let path = s.rig.dir().join("b");
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        s.go(":split b<CR>");
        assert_eq!(said(&mut s.tui), "E17: \"b\" is a directory");
        std::fs::remove_dir(&path).unwrap();
        s.go(way.0);
        assert_eq!(s.start(), "other", "{way:?}: {}", said(&mut s.tui));
    }
}

/// A file that stays and would not make the room is not named: what helps
/// is to save the others.
#[test]
fn no_file_is_named_that_would_not_help() {
    let mut s = Scene::new("room-unnamed", 5);
    s.rig.file("small", b"small\n");
    s.go(":e small<CR>:bd<CR>");
    std::fs::remove_file(s.rig.dir().join("small")).unwrap();
    s.go(":e f0<CR>:split f1<CR>:split f2<CR>:split f3<CR>:split f4<CR>");
    assert_eq!(s.start(), "3....", "{}", s.log());
    assert_eq!(said(&mut s.tui), "E: ".to_string() + FULL);
    assert!(!s.log().contains("no room"), "{}", s.log());
}

/// A closed file that grew past what opens as a text: opened anew when it
/// was only read, and said to be kept when it was saved here.
#[test]
fn a_closed_file_past_the_largest_text_opens_or_is_said_to_be_kept() {
    let mut s = Scene::new("room-outgrown", 2);
    let grown = vec![b'+'; 65 * MIB];
    s.go(":e f0<CR>:bd<CR>");
    s.rig.file("f0", &grown);
    s.go(":e f0<CR>");
    let shown = lines(&mut s.tui).swap_remove(0);
    assert_eq!(shown, "68157440 bytes; mount a view to inspect");
    s.go(":bd<CR>:e f1<CR>x:w<CR>:bd<CR>");
    s.rig.file("f1", &grown);
    s.go(":e f1<CR>");
    let kept = "f1 has grown past 64 MiB, its old text is kept";
    assert!(s.log().contains(kept), "{}", s.log());
}

/// Such a file does not stand in the way of advice that helps: to close a
/// window, or to write the files that are gone.
#[test]
fn a_closed_file_past_the_largest_text_is_not_named_for_another() {
    let grown = vec![b'+'; 65 * MIB];
    let scene = |name: &str| {
        let mut s = Scene::new(name, 6);
        s.go(":e f0<CR>rx:w<CR>:bd<CR>");
        s.rig.file("f0", &grown);
        s
    };
    let mut s = scene("room-outgrown-windows");
    s.go(":e f1<CR>:split f2<CR>:split f3<CR>:split f4<CR>");
    assert_eq!(s.start(), "3....", "{}", s.log());
    assert_eq!(said(&mut s.tui), "E: ".to_string() + FULL);
    s.go(":close<CR>:split f4<CR>");
    assert_eq!(s.start(), "4....", "{}", s.log());
    let mut s = scene("room-outgrown-gone");
    for name in ["f1", "f2", "f3"] {
        s.go(&format!(":e {name}<CR>:bd<CR>"));
        std::fs::remove_file(s.rig.dir().join(name)).unwrap();
    }
    s.go(":e f4<CR>");
    let gone = "no room: f1 is gone from the disk, :e f1 and :w first";
    assert!(s.log().contains(gone), "{}", s.log());
    // One of the two is shown while the next opens.
    s.go(":e f1<CR>:w<CR>:e f2<CR>:w<CR>:e f4<CR>");
    assert_eq!(s.start(), "4....", "{}", s.log());
}
