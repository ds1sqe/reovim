//! The words of `:w` that Neovim does not take as a file's name.

mod common;

use std::os::unix::fs::PermissionsExt;
use std::rc::Rc;
use std::time::Instant;

use common::{completed, one};
use reovim_client::Host;
use reovim_client_tui::{Step, Tui};
use reovim_plugin_vim_host::Editor;
use reovim_rig::{DISK_WAIT, Rig, opened, typed};

const ALL: &[u8] = b"ONE\ntwo\n";

/// An editor over `a.txt`, whose first line has changed.
struct Scene {
    rig: Rig,
    host: Rc<Host>,
    editor: Rc<Editor>,
    tui: Tui,
}

fn editor(rig: &Rig, file: &str) -> (Rc<Host>, Rc<Editor>, Tui) {
    let (host, editor) = (rig.utilities(), Editor::new());
    let table = one(editor.clone());
    let clip = rig.clipping();
    let tui = opened(&host, table, clip, "", Some(file), None).unwrap();
    (host, editor, tui)
}

impl Scene {
    fn new(name: &str) -> Self {
        let rig = Rig::new(&format!("write-words-{name}"));
        rig.file("a.txt", b"one\ntwo\n");
        rig.file("old", b"old\n");
        rig.load("hex", reovim_module_hex::boot("")).unwrap();
        let (host, editor, tui) = editor(&rig, "a.txt");
        let mut scene = Self { rig, host, editor, tui };
        scene.go(":s/one/ONE/<CR>");
        scene
    }

    fn go(&mut self, keys: &str) -> Step {
        completed(&self.host, &mut self.tui, keys)
    }

    /// What the row says after `keys`, which leave the editor open.
    fn says(&mut self, keys: &str) -> String {
        assert!(!matches!(self.go(keys), Step::Quit(_)), "{keys}");
        self.editor.message()
    }

    fn names(&self) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(self.rig.dir())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    /// For a file too long to be shown where it differs.
    fn has(&self, name: &str, bytes: &[u8]) -> bool {
        self.rig.disk(name) == bytes
    }

    fn disk(&self, name: &str) -> String {
        String::from_utf8(self.rig.disk(name)).unwrap()
    }
}

#[test]
fn a_word_that_is_no_name_makes_no_file() {
    let mut scene = Scene::new("refused");
    let before = scene.names();
    for command in ["w", "w!", "1w", "up", "wq", "x", "exit"] {
        for (word, says) in [
            ("!cat", "E319: :w cannot send text to a command."),
            ("!", "E319: :w cannot send text to a command."),
            ("$HOME/x", "E79: Cannot expand $ in a file name."),
            ("%.bak", "E79: Cannot expand % in a file name."),
            ("d/#", "E79: Cannot expand # in a file name."),
            (">> $HOME/x", "E"),
            (">> %.bak", "E"),
            ("> old", "E494: Use w or w>>"),
        ] {
            let said = scene.says(&format!(":{command} {word}<CR>"));
            assert!(said.starts_with(says), "{command} {word}: {said}");
            assert_eq!(scene.names(), before, "{command} {word}");
        }
    }
    for command in ["wq", "x", "exit", "wq!"] {
        let said = scene.says(&format!(":{command} >> old<CR>"));
        assert!(said.starts_with("E494: Only :w and :up append"), "{said}");
        assert_eq!(scene.names(), before, "{command}");
    }
    assert_eq!(scene.disk("old"), "old\n");
    assert_eq!(scene.disk("a.txt"), "one\ntwo\n");
}

#[test]
fn a_backslash_makes_the_word_a_name() {
    let mut scene = Scene::new("escaped");
    for (word, name) in [
        ("\\!cat", "!cat"),
        ("\\>>x", ">>x"),
        ("\\$HOME", "$HOME"),
        ("\\%.bak", "%.bak"),
        ("a\\#1\\%", "a#1%"),
        ("./!y", "!y"),
        ("b$", "b$"),
        ("c>>d!", "c>>d!"),
        ("e\\f", "e\\f"),
    ] {
        assert_eq!(scene.says(&format!(":w {word}<CR>")), "written", "{word}");
        assert_eq!(scene.rig.disk(name), ALL, "{word}");
    }
    assert_eq!(scene.says(":1w \\%1<CR>"), "written");
    assert_eq!(scene.disk("%1"), "ONE\n");
    assert_eq!(scene.says(":w! >> \\%1<CR>"), "appended");
    assert_eq!(scene.disk("%1"), "ONE\nONE\ntwo\n");
    assert_eq!(scene.go(":wq \\%2<CR>:q!<CR>"), Step::Quit(0));
    assert_eq!(scene.rig.disk("%2"), ALL);
}

#[test]
fn lines_go_behind_what_a_file_has() {
    for (at, (keys, had, has)) in [
        (":w >> old", "old\n", "old\nONE\ntwo\n"),
        (":w>>old", "old\n", "old\nONE\ntwo\n"),
        (":w! >>old", "old\n", "old\nONE\ntwo\n"),
        (":up >> old", "old\n", "old\nONE\ntwo\n"),
        (":2w >> old", "old\n", "old\ntwo\n"),
        // As in Neovim the first line goes on the unended last one.
        (":1w >> old", "no end", "no endONE\n"),
        (":1w >> old", "x\r\n", "x\r\nONE\n"),
        (":w >> old", "", "ONE\ntwo\n"),
        (":g/o/.w >> old", "", "two\n"),
    ]
    .into_iter()
    .enumerate()
    {
        let mut scene = Scene::new(&format!("append-{at}"));
        scene.rig.file("old", had.as_bytes());
        let said = scene.says(&format!("{keys}<CR>"));
        assert_eq!((&*said, &*scene.disk("old")), ("appended", has), "{keys}");
        // It was no save of this text.
        assert_eq!(scene.disk("a.txt"), "one\ntwo\n", "{keys}");
        assert!(scene.says(":q<CR>").starts_with("E37:"), "{keys}");
        assert_eq!(scene.says(":w<CR>"), "written", "{keys}");
        assert_eq!(scene.rig.disk("a.txt"), ALL, "{keys}");
        assert_eq!(scene.disk("old"), has, "{keys}");
    }
}

#[test]
fn each_line_of_a_global_is_appended_in_turn() {
    let mut scene = Scene::new("global");
    assert_eq!(scene.says(":g/./.w >> old<CR>"), "appended");
    assert_eq!(scene.disk("old"), "old\nONE\ntwo\n");
    scene.go(":1w >> old<CR>:2w >> old<CR>:2w >> old<CR>");
    assert_eq!(scene.disk("old"), "old\nONE\ntwo\nONE\ntwo\ntwo\n");
}

#[test]
fn the_lines_have_the_ends_of_the_text_they_come_from() {
    let mut scene = Scene::new("ends");
    scene.rig.file("dos", b"x\r\ny\r\n");
    scene.rig.file("bare", b"n1\nn2");
    scene.go(":w<CR>:e dos<CR>");
    assert_eq!(scene.says(":w >> old<CR>"), "appended");
    assert_eq!(scene.disk("old"), "old\nx\r\ny\r\n");
    scene.go(":e bare<CR>");
    assert_eq!(scene.says(":w >> dos<CR>"), E139);
    assert_eq!(scene.says(":w >> old<CR>"), "appended");
    assert_eq!(scene.disk("old"), "old\nx\r\ny\r\nn1\nn2\n");
    assert_eq!(scene.disk("bare"), "n1\nn2");
}

const E139: &str = "E139: File is loaded in another buffer";

#[test]
fn a_file_that_is_missing_is_made_only_with_a_bang() {
    let mut scene = Scene::new("missing");
    let missing = "E212: Can't open file for writing: no file \"new\" \
                   (add ! to make it)";
    let before = scene.names();
    for keys in [":w >> new<CR>", ":1w >> new<CR>", ":up >> new<CR>"] {
        assert_eq!(scene.says(keys), missing, "{keys}");
        assert_eq!(scene.names(), before, "{keys}");
    }
    assert_eq!(scene.says(":w! >> new<CR>"), "appended");
    assert_eq!(scene.rig.disk("new"), ALL);
    std::fs::create_dir(scene.rig.dir().join("dir")).unwrap();
    assert_eq!(scene.says(":w >> dir<CR>"), "E502: \"dir\" is a directory");
}

#[test]
fn the_own_file_grows_and_is_saved_over_after_it() {
    for keys in [":w >><CR>", ":w >> a.txt<CR>"] {
        let mut scene = Scene::new("own");
        assert_eq!(scene.says(keys), "appended");
        assert_eq!(scene.disk("a.txt"), "one\ntwo\nONE\ntwo\n");
        assert!(scene.says(":q<CR>").starts_with("E37:"));
        assert_eq!(scene.says(":w<CR>"), "written");
        assert_eq!(scene.rig.disk("a.txt"), ALL);
        std::fs::remove_file(scene.rig.dir().join("a.txt")).unwrap();
        assert!(scene.says(keys).ends_with("(add ! to make it)"));
        assert_eq!(scene.says(&keys.replace('w', "w!")), "appended");
        assert_eq!(scene.rig.disk("a.txt"), ALL);
        // It is still the file of this text, and no other program's.
        assert_eq!(scene.says(":w<CR>"), "written", "{keys}");
    }
}

#[test]
fn a_text_without_a_file_keeps_its_name_when_it_is_appended() {
    let mut scene = Scene::new("unnamed");
    scene.go(":w<CR>:enew<CR>:new<CR>");
    assert_eq!(scene.says(":w >> old<CR>"), "appended");
    assert_eq!(scene.disk("old"), "old\n");
    scene.go("in<Esc>");
    assert_eq!(scene.says(":w >><CR>"), "E32: No file name");
    assert_eq!(scene.says(":w >> old<CR>"), "appended");
    assert_eq!(scene.disk("old"), "old\nn\n");
    assert_eq!(scene.says(":w<CR>"), "E32: No file name");
}

#[test]
fn a_view_that_is_no_text_is_not_appended() {
    let mut scene = Scene::new("view");
    scene.go(":w<CR>:mount hex<CR>");
    assert!(scene.editor.text().contains("4f4e"), "{}", scene.editor.text());
    let said = scene.says(":w >> old<CR>");
    assert!(said.ends_with(">> takes lines of text only"), "{said}");
    assert_eq!(scene.disk("old"), "old\n");
}

#[test]
fn every_name_of_a_file_has_the_appended_lines() {
    let mut scene = Scene::new("links");
    let dir = scene.rig.dir().to_path_buf();
    std::fs::hard_link(dir.join("old"), dir.join("hard")).unwrap();
    std::os::unix::fs::symlink("old", dir.join("soft")).unwrap();
    assert_eq!(scene.says(":1w >> hard<CR>"), "appended");
    assert_eq!(scene.says(":2w >> soft<CR>"), "appended");
    assert_eq!(scene.disk("old"), "old\nONE\ntwo\n");
    assert_eq!(scene.disk("hard"), "old\nONE\ntwo\n");
    assert!(dir.join("soft").is_symlink());
}

/// Another program adds a line while the copy is on its way to the disk.
#[test]
fn a_file_that_changes_meanwhile_keeps_its_bytes() {
    let mut scene = Scene::new("meanwhile");
    let path = scene.rig.dir().join("old");
    let held = reovim_host::fs::hold_save(path.to_str().unwrap());
    let sequence = reovim_rig::save_state(&scene.host).unwrap().sequence;
    typed(&mut scene.tui, ":w >> old<CR>");
    let deadline = Instant::now() + DISK_WAIT;
    while !held.reached() {
        assert!(Instant::now() < deadline, "the copy was never made");
        scene.tui.tick().unwrap();
    }
    scene.rig.file("old", b"old\ntheirs\n");
    drop(held);
    reovim_rig::finish_write_since(&scene.host, &mut scene.tui, sequence);
    let said = scene.editor.message();
    assert!(said.ends_with("give the command again"), "{said}");
    assert_eq!(scene.disk("old"), "old\ntheirs\n");
    assert_eq!(scene.says(":w >> old<CR>"), "appended");
    assert_eq!(scene.disk("old"), "old\ntheirs\nONE\ntwo\n");
}

/// The editor has found no file there, and another program makes one while
/// the copy is on its way.
#[test]
fn a_file_that_is_made_meanwhile_keeps_its_bytes() {
    for keys in [":w! >> new<CR>", ":w! new<CR>"] {
        let mut scene = Scene::new("made");
        let path = scene.rig.dir().join("new");
        let held = reovim_host::fs::hold_save(path.to_str().unwrap());
        let sequence = reovim_rig::save_state(&scene.host).unwrap().sequence;
        typed(&mut scene.tui, keys);
        let deadline = Instant::now() + DISK_WAIT;
        while !held.reached() {
            assert!(Instant::now() < deadline, "the copy was never made");
            scene.tui.tick().unwrap();
        }
        scene.rig.file("new", b"theirs\n");
        drop(held);
        reovim_rig::finish_write_since(&scene.host, &mut scene.tui, sequence);
        let said = scene.editor.message();
        let made = "new was made meanwhile, give the command again";
        assert!(said.ends_with(made), "{keys}: {said}");
        assert_eq!(scene.disk("new"), "theirs\n", "{keys}");
    }
}

/// Also one that became read-only after the editor read it.
#[test]
fn a_read_only_file_grows_only_with_a_bang() {
    for (keys, name, had) in [
        (":w >> old<CR>", "old", "old\n"),
        (":1w >> old<CR>", "old", "old\n"),
        (":w >><CR>", "a.txt", "one\ntwo\n"),
        (":up >> a.txt<CR>", "a.txt", "one\ntwo\n"),
    ] {
        let mut scene = Scene::new("read-only");
        let path = scene.rig.dir().join(name);
        let mode = std::fs::Permissions::from_mode(0o444);
        std::fs::set_permissions(&path, mode).unwrap();
        let refusal =
            format!("E505: \"{name}\" is read-only (add ! to override)");
        assert_eq!(scene.says(keys), refusal, "{keys}");
        assert_eq!(scene.disk(name), had, "{keys}");
        let forced = keys.replacen(" >>", "! >>", 1);
        assert_eq!(scene.says(&forced), "appended", "{forced}");
        let has = scene.disk(name);
        assert!(has.starts_with(&format!("{had}ONE\n")), "{forced}: {has}");
        assert_eq!(
            path.metadata().unwrap().permissions().mode() & 0o777,
            0o444
        );
    }
}

/// One message to the server has no room for these.
#[test]
fn a_file_of_many_mib_grows_too() {
    let mut scene = Scene::new("parts");
    let had = b"0123456789abcde\n".repeat(20 << 16);
    scene.rig.file("old", &had);
    assert_eq!(scene.says(":w >> old<CR>"), "appended");
    assert!(scene.has("old", &[&had[..], ALL].concat()));
    // A whole text of that size, behind a short file and a missing one.
    scene.go(":w<CR>:e old<CR>");
    scene.rig.file("short", b"old\n");
    let text = [&had[..], ALL].concat();
    assert_eq!(scene.says(":w >> short<CR>"), "appended");
    assert!(scene.has("short", &[b"old\n", &text[..]].concat()));
    assert_eq!(scene.says(":w! >> new<CR>"), "appended");
    assert!(scene.has("new", &text));
    let said = scene.says(":1w >><CR>");
    assert!(said.contains("old would reach 16 MiB"), "{said}");
    assert!(scene.has("old", &text));
}

/// The message needs some room itself, so the limit is a little below.
#[test]
fn the_own_file_grows_up_to_one_message() {
    const LARGEST: usize = (16 << 20) - 4096;
    let mut scene = Scene::new("one-message");
    let mut had = b"0123456789abcde\n".repeat(LARGEST / 16 - 1);
    scene.rig.file("old", &had);
    scene.go(":e old<CR>");
    assert_eq!(scene.says(":1w >><CR>"), "appended");
    had.extend(b"0123456789abcde\n");
    assert!(scene.has("old", &had));
    let said = scene.says(":1w >><CR>");
    assert!(said.contains("old would reach 16 MiB"), "{said}");
    assert!(scene.has("old", &had));
}

/// The parts are guarded as the one message is.
#[test]
fn a_file_of_many_mib_that_changes_meanwhile_keeps_its_bytes() {
    let mut scene = Scene::new("parts-meanwhile");
    let had = b"0123456789abcde\n".repeat(20 << 16);
    scene.rig.file("old", &had);
    let path = scene.rig.dir().join("old");
    let held = reovim_host::fs::hold_save(path.to_str().unwrap());
    let sequence = reovim_rig::save_state(&scene.host).unwrap().sequence;
    typed(&mut scene.tui, ":w >> old<CR>");
    let deadline = Instant::now() + DISK_WAIT;
    while !held.reached() {
        assert!(Instant::now() < deadline, "the copy was never made");
        scene.tui.tick().unwrap();
    }
    scene.rig.file("old", b"theirs\n");
    drop(held);
    reovim_rig::finish_write_since(&scene.host, &mut scene.tui, sequence);
    let said = scene.editor.message();
    assert!(said.ends_with("give the command again"), "{said}");
    assert_eq!(scene.disk("old"), "theirs\n");
    // A second name cannot stay with one that is replaced in parts.
    scene.rig.file("old", &had);
    std::fs::hard_link(&path, scene.rig.dir().join("hard")).unwrap();
    let said = scene.says(":w >> old<CR>");
    assert!(said.contains("has other names and is too large"), "{said}");
    assert!(scene.has("old", &had));
}

/// What Tab puts on the line names the file that it found.
#[test]
fn tab_writes_the_backslash_that_a_name_needs() {
    for (begun, name) in [
        ("q", "q#1%.txt"),
        ("q\\#", "q#1%.txt"),
        ("$", "$HOME"),
        ("\\$", "$HOME"),
        ("!", "!cat"),
        ("\\>", ">>x"),
        ("b$", "b$c"),
    ] {
        for (command, ends) in [("w!", "written"), ("w! >>", "appended")] {
            let mut scene = Scene::new("tab");
            scene.rig.file(name, b"");
            let keys = format!(":{command} {begun}<Tab><CR>");
            let said = scene.says(&keys);
            assert_eq!(said, ends, "{keys} {name}");
            assert_eq!(scene.rig.disk(name), ALL, "{keys} {name}");
        }
        // `:e` takes the name as it is.
        let mut scene = Scene::new("tab-edit");
        scene.rig.file(name, b"here\n");
        let plain = begun.trim_start_matches('\\').replace('\\', "");
        scene.go(&format!(":w<CR>:e {plain}<Tab><CR>"));
        assert_eq!(scene.editor.text(), "here\n", "{name}");
    }
}

/// `:w! ab ` writes `ab`, so Tab behind `ab` does not offer `ab `, nor one
/// with another blank there.
#[test]
fn tab_offers_no_name_with_a_blank_at_its_edge() {
    let mut scene = Scene::new("tab-edge");
    for name in ["ab\t", "ab ", "ab\u{3000}", "abc", " b"] {
        scene.rig.file(name, b"");
    }
    assert_eq!(scene.says(":w! ab<Tab><CR>"), "written");
    assert_eq!(scene.rig.disk("abc"), ALL);
}

/// A name has the spaces that are typed in it, so no Tab begins another.
#[test]
fn tab_completes_one_name_with_its_spaces() {
    for (keys, name) in [
        ("ab<Tab><Tab><Tab>", "abc"),
        ("two w<Tab><Tab>", "two words"),
        (">> ab<Tab><Tab>", "abc"),
        (">>two w<Tab>", "two words"),
        (" >> ab<Tab><Tab>", "abc"),
    ] {
        let mut scene = Scene::new("tab-spaces");
        for file in ["abc", "two words", "words"] {
            scene.rig.file(file, b"");
        }
        let names = scene.names();
        for range in ["1,2", ""] {
            scene.rig.file(name, b"");
            scene.go(&format!(":{range}w! {keys}<CR>"));
            assert_eq!(scene.names(), names, "{range} {keys}");
            assert_eq!(scene.rig.disk(name), ALL, "{range} {keys}");
        }
        scene.rig.file(name, b"here\n");
        let keys = keys.trim_start_matches(['>', ' ']);
        scene.go(&format!(":w<CR>:e {keys}<CR>"));
        assert_eq!(scene.editor.text(), "here\n", "{keys}");
    }
}

#[test]
fn tab_completes_the_word_that_a_command_takes() {
    let mut scene = Scene::new("tab-commands");
    scene.rig.file("abc", b"");
    std::fs::create_dir(scene.rig.dir().join("my dir")).unwrap();
    for (keys, shown) in [
        ("wq ab", "wq abc"),
        ("x ab", "xit abc"),
        ("%up ab", "%update abc"),
        ("explore my d", "explore my dir/"),
        ("set number relativen", "set number relativenumber"),
    ] {
        scene.go(&format!(":{keys}<Tab>"));
        let frame = scene.tui.frame(80, 24).unwrap();
        let row = frame.lines.last().unwrap().trim();
        assert_eq!(row, format!(":{shown}"), "{keys}");
        scene.go("<Esc>");
    }
}

#[test]
fn a_file_over_64_mib_is_left_alone() {
    let mut scene = Scene::new("large");
    let file = std::fs::File::options()
        .write(true)
        .open(scene.rig.dir().join("old"))
        .unwrap();
    let length = (64 << 20) + 1;
    file.set_len(length).unwrap();
    let said = scene.says(":w >> old<CR>");
    assert!(said.ends_with("old is over 64 MiB"), "{said}");
    assert_eq!(file.metadata().unwrap().len(), length);
}
