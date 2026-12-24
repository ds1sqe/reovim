//! `..` in a typed name is the directory the system finds there: above
//! the one a link leads to, and nowhere where there is no directory.

mod common;

use std::cell::Cell;
use std::os::unix::fs::symlink;
use std::rc::Rc;

use common::{completed, one};
use reovim_client::Host;
use reovim_client::dev::Clip;
use reovim_client_tui::Tui;
use reovim_kernel_interface::Op;
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, opened};

const FILES: [&str; 5] =
    ["here/a", "here/c", "here/plain/a", "other/a", "other/deep/a"];

struct Place {
    rig: Rig,
    host: Rc<Host>,
    editor: Rc<Editor>,
    tui: Tui,
}

impl Place {
    /// `here/c` open in `here`, where `lo` leads to `other/deep`, `out`
    /// out of the server's directory, `broken` nowhere and `loop` to
    /// itself.
    fn new() -> Self {
        Self::standing("here", "here/c")
    }

    /// The same with the editor started in `dir` on `open`.
    fn standing(dir: &str, open: &str) -> Self {
        let name = std::thread::current().name().unwrap().replace("::", "-");
        let rig = Rig::new(&name);
        for dir in ["here/plain", "other/deep"] {
            std::fs::create_dir_all(rig.dir().join(dir)).unwrap();
        }
        for file in FILES {
            rig.file(file, format!("{file}\n").as_bytes());
        }
        for (to, link) in [
            ("../other/deep", "lo"),
            ("lo", "lo2"),
            (".", "dot"),
            ("/", "out"),
            ("nowhere", "broken"),
            ("loop", "loop"),
        ] {
            symlink(to, rig.dir().join("here").join(link)).unwrap();
        }
        let host = rig.utilities();
        let editor = Editor::new();
        let table = one(editor.clone());
        let tui =
            opened(&host, table, Clip::none(), dir, Some(open), None).unwrap();
        Self { rig, host, editor, tui }
    }

    fn go(&mut self, keys: &str) {
        completed(&self.host, &mut self.tui, keys);
    }

    /// The files whose text is not what [`Place::new`] gave them.
    fn changed(&self) -> Vec<(String, String)> {
        let dirs = [".", "here", "here/plain", "other", "other/deep"];
        let mut found: Vec<_> = dirs
            .iter()
            .flat_map(|dir| self.rig.dir().join(dir).read_dir().unwrap())
            .map(|entry| entry.unwrap().path())
            .filter(|path| !path.is_symlink() && path.is_file())
            .map(|path| {
                let name = path.strip_prefix(self.rig.dir()).unwrap();
                let name = String::from(name.to_str().unwrap());
                (name, std::fs::read_to_string(&path).unwrap())
            })
            .filter(|(name, text)| *text != format!("{name}\n"))
            .collect();
        found.sort();
        found
    }
}

fn wrote(file: &str, text: &str) -> Vec<(String, String)> {
    vec![(file.into(), text.into())]
}

#[test]
fn a_climb_from_a_link_opens_and_saves_the_file_the_system_finds() {
    for (name, file) in [
        ("lo/../a", "other/a"),
        ("./lo/.././a", "other/a"),
        ("/here/lo/../a", "other/a"),
        ("lo/../deep/../a", "other/a"),
        ("lo/../../here/a", "here/a"),
        ("plain/../a", "here/a"),
        ("lo/a", "other/deep/a"),
    ] {
        for open in ["e", "sp", "vs", "tabnew"] {
            let mut it = Place::new();
            it.go(&format!(":{open} {name}<CR>ix<Esc>:w<CR>"));
            let text = format!("x{file}\n");
            assert_eq!(it.changed(), wrote(file, &text), "{open} {name}");
        }
        let mut it = Place::new();
        it.go(&format!(":w! {name}<CR>"));
        assert_eq!(it.changed(), wrote(file, "here/c\n"), "w! {name}");
    }
}

#[test]
fn a_new_file_after_a_climb_is_in_the_directory_the_system_finds() {
    for open in ["e", "sp"] {
        let mut it = Place::new();
        it.go(&format!(":{open} lo/../new<CR>ix<Esc>:w<CR>"));
        assert_eq!(it.changed(), wrote("other/new", "x\n"), "{open}");
    }
    let mut it = Place::new();
    it.go(":w lo/../new<CR>");
    assert_eq!(it.changed(), wrote("other/new", "here/c\n"));
    it.go(":w lo/../made/new<CR>");
    assert_eq!(it.rig.disk("other/made/new"), b"here/c\n");
    assert!(!it.rig.dir().join("here/made").exists());
}

#[test]
fn a_climb_from_no_directory_opens_and_writes_nothing_and_says_why() {
    let none = "no directory before \"..\" in";
    let out = "outside the server's directory:";
    let mut it = Place::new();
    for (name, why) in [
        ("broken/../a", none),
        ("broken/../new", none),
        ("loop/../a", none),
        ("nodir/../a", none),
        ("nodir/../new", none),
        ("a/../c", none),
        ("lo/../nodir/../a", none),
        ("../../a", out),
        ("out/../a", out),
    ] {
        for (open, code) in [
            ("e", "E345: Can't find file"),
            ("sp", "E345: Can't find file"),
            ("w", "E212: Can't open file for writing"),
            ("w!", "E212: Can't open file for writing"),
        ] {
            it.go(&format!(":{open} {name}<CR>"));
            let said = format!("{code}: {why} \"{name}\"");
            assert_eq!(it.editor.message(), said, "{open} {name}");
            assert_eq!(it.editor.text(), "here/c\n", "{open} {name}");
            assert_eq!(it.changed(), [], "{open} {name}");
            assert!(!it.rig.dir().join("here/nodir").exists());
        }
    }
}

#[test]
fn two_spellings_of_a_climb_are_one_buffer() {
    let mut it = Place::new();
    it.go(":e lo/../a<CR>ix<Esc>:e ../other/a<CR>");
    assert_eq!(it.editor.text(), "xother/a\n");
    it.go(":buffers<CR>");
    let listed = it.editor.text();
    assert_eq!(listed.lines().count(), 2, "{listed}");
}

#[test]
fn a_name_under_the_cursor_and_a_completed_one_climb_as_well() {
    for (keys, text) in [
        ("cclo/../a<Esc>:w<CR>gF", "other/a\n"),
        ("ccbroken/../a<Esc>:w<CR>gF", "broken/../a\n"),
        // From the file's own directory, which is itself a link.
        (":e lo/m.md<CR>i[l](../a)<Esc>:w<CR>gF", "other/a\n"),
        (":e m.md<CR>i[l](broken/../a)<Esc>:w<CR>gF", "[l](broken/../a)\n"),
    ] {
        let mut it = Place::new();
        it.go(keys);
        assert_eq!(it.editor.text(), text, "{keys}");
        let said = it.editor.message();
        assert_eq!(said.contains("broken/../a"), text.contains(".."));
    }
    let mut it = Place::new();
    it.go(":e lo/../de<Tab>a<CR>");
    assert_eq!(it.editor.text(), "other/deep/a\n");
}

#[test]
fn a_name_without_a_climb_asks_nothing_more() {
    let mut it = Place::new();
    let above = Rc::new(Cell::new(0));
    let seen = above.clone();
    it.rig.observe(move |op| {
        if matches!(op, Op::Call { api, .. }
            if *api == reovim_fs_api::above::hash())
        {
            seen.set(seen.get() + 1);
        }
    });
    it.go(":e lo/a<CR>:sp plain/a<CR>:w! new<CR>:e plain/new<CR>");
    assert_eq!(above.get(), 0);
    // Once for the name typed, once for `../other/a`, which is shown.
    it.go(":e lo/../a<CR>");
    assert_eq!(above.get(), 2);
}

#[test]
fn after_cd_a_name_is_read_from_the_directory_the_system_finds() {
    for (cd, dir) in [
        (":cd lo/..<CR>", "other"),
        (":cd lo2/..<CR>", "other"),
        (":cd lo<CR>:cd ..<CR>", "other"),
        (":cd lo/../deep<CR>:cd ..<CR>", "other"),
        (":cd lo/../../here<CR>", "here"),
        (":cd plain<CR>:cd ..<CR>", "here"),
        (":cd plain/..<CR>", "here"),
        (":cd lo<CR>", "other/deep"),
        (":cd plain<CR>:cd ../lo/..<CR>", "other"),
        // Refused, so the editor stays where it is.
        (":cd broken/..<CR>", "here"),
        (":cd nodir/..<CR>", "here"),
        (":cd a/..<CR>", "here"),
        (":cd out/..<CR>", "here"),
    ] {
        let mut it = Place::new();
        it.go(&format!("{cd}:w new<CR>:e a<CR>ix<Esc>:w<CR>"));
        let (a, new) = (format!("{dir}/a"), format!("{dir}/new"));
        let mut want = wrote(&a, &format!("x{a}\n"));
        want.extend(wrote(&new, "here/c\n"));
        assert_eq!(it.changed(), want, "{cd}");
    }
}

/// The names of `:point --relative` and of the notices on the row.
#[test]
fn a_shown_name_typed_back_is_the_same_file() {
    let files = ["here/a", "here/plain/a", "other/a", "other/deep/a"];
    for dir in [
        "here",
        "here/plain",
        "here/lo",
        "here/lo2",
        "here/dot",
        "here/dot/plain",
        "other/deep",
    ] {
        for file in files {
            let mut it = Place::standing(dir, file);
            it.go(":point --relative<CR>");
            let shown = it.editor.message();
            let name = shown.strip_suffix(":1").unwrap().to_owned();
            it.go(&format!(":e /here/c<CR>:e {name}<CR>"));
            let text = format!("{file}\n");
            assert_eq!(it.editor.text(), text, "{dir}: {name}");
            // Another program's change names the file on the row.
            it.rig.file(file, b"changed outside\n");
            it.go("ix<Esc>:w<CR>");
            let said = it.editor.message();
            assert!(said.contains(&format!("\"{name}\"")), "{dir}: {said}");
        }
    }
    // A name through no link stays short.
    for (dir, file, name) in [
        ("here/plain", "here/a", "../a:1"),
        ("here/lo", "here/a", "/here/a:1"),
        ("here/lo", "here/lo/a", "a:1"),
    ] {
        let mut it = Place::standing(dir, file);
        it.go(":point --relative<CR>");
        assert_eq!(it.editor.message(), name);
    }
}

/// Twenty lines in `other/a` and in the file beside the link.
fn long() -> Place {
    let it = Place::new();
    for file in ["here/a", "other/a"] {
        it.rig.file(file, "a line\n".repeat(20).as_bytes());
    }
    it
}

fn at(it: &Place) -> String {
    common::cat(&it.host, "point").trim().into()
}

#[test]
fn a_place_after_a_climb_is_in_the_file_the_system_finds() {
    for open in ["e", "sp", "tabnew"] {
        let mut it = long();
        it.go(&format!(":{open} lo/../a:12.2-4<CR>"));
        assert_eq!(at(&it), "/other/a:12.2-4", "{open}");
    }
    let mut it = long();
    it.rig.file("here/read", b"see lo/../a:12-14: moved to x/../y\n");
    for keys in ["gF", "gd"] {
        it.go(&format!(":e read<CR>5l{keys}"));
        assert_eq!(at(&it), "/other/a:12-14", "{keys}");
        it.go("<Esc>");
    }
    // Beside the file it is written in, which is not where the editor is.
    symlink("../here/plain", it.rig.dir().join("other/near")).unwrap();
    it.rig.file("other/read", b"near/../a:7\n");
    for keys in ["gF", "gd"] {
        it.go(&format!(":e /other/read<CR>{keys}"));
        assert_eq!(at(&it), "/here/a:7", "{keys}");
    }
}

#[test]
fn a_copied_place_after_a_climb_opens_again() {
    let mut it = Place::standing("here/lo", "other/a");
    it.rig.file("here/a", "a line\n".repeat(20).as_bytes());
    for dir in ["/here/lo", "/other"] {
        it.go(&format!(":cd {dir}<CR>:e /here/a<CR>12G"));
        it.go(":point -yank -relative<CR>:e /other/deep/a<CR>O<Esc>p0gF");
        assert_eq!(at(&it), "/here/a:12", "{dir}");
        it.go(":e! /other/deep/a<CR>");
    }
}

#[test]
fn a_place_after_a_climb_from_no_directory_says_why() {
    let mut it = Place::new();
    for open in ["e", "sp"] {
        it.go(&format!(":{open} nodir/../a:3<CR>"));
        let row = reovim_rig::said(&mut it.tui);
        let why = "no directory before \"..\" in \"nodir/../a:3\"";
        assert!(row.contains(why), "{open}: {row}");
        assert_eq!(at(&it), "/here/c:1");
    }
}

#[test]
fn a_place_after_a_climb_behind_a_host_is_on_that_host() {
    let mut it = long();
    it.editor.set_host_name(Some("x1c".into()));
    it.editor.set_home_directory(Some("/here".into()));
    it.rig.file("here/read", b"x1c:~/lo/../a:12-14\n");
    let typed = ":e x1c:~/lo/../a:12-14<CR>";
    for keys in [typed, ":e read<CR>gF", ":e read<CR>gd"] {
        it.go(keys);
        assert_eq!(at(&it), "/other/a:12-14", "{keys}");
        it.go("<Esc>");
    }
    it.go(":e x1c:~/nodir/../a:3<CR>");
    let row = reovim_rig::said(&mut it.tui);
    assert!(row.contains("no directory before \"..\""), "{row}");
}
