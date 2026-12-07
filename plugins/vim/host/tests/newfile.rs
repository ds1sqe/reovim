//! What the tui hands Vim when it starts it, through the tui on the
//! rig: a name that is not on disk — what the status says on the
//! first frame, what `:q` leaves, what the first write makes — and
//! the line `+N` begins at. The corpus cannot judge these: nvim
//! records no message, a case's file is always there, and a case
//! always begins at the first line.

mod common;
use common::completed as typed;

use std::rc::Rc;

use reovim_client::Host;
use reovim_client::dev::{Clip, Table};
use reovim_client_tui::{Step, Tui};
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, frame, opened, status};

/// What a write says when the file it would make is there already.
const E13: &str = "E13: File exists (add ! to override)";
/// What a write says when the host would not make the file.
const E212: &str = "E212: Can't open file for writing";

/// The editor `file` opens in, started in `dir`, at `line`: the tui
/// and the Vim the table gave it.
fn editor(
    rig: &Rig,
    dir: &str,
    file: Option<&str>,
    line: Option<u64>,
) -> (Rc<Host>, Tui, Rc<Editor>) {
    let vim = Editor::new();
    let one = vim.clone();
    let table: Table =
        Box::new(move |_| Some((String::from("vim"), one.booted())));
    let host = rig.utilities();
    let tui = opened(&host, table, Clip::none(), dir, file, line).unwrap();
    (host, tui, vim)
}

/// `file`, a name under the root, in an editor of its own.
fn open(rig: &Rig, file: &str) -> (Rc<Host>, Tui) {
    let (host, tui, _) = editor(rig, "", Some(file), None);
    (host, tui)
}

#[test]
fn a_new_file_is_announced_and_made_by_its_first_write() {
    let rig = Rig::new("new-file");
    let (host, mut tui) = open(&rig, "memo.md");
    assert_eq!(status(&mut tui), "memo.md  1:1  r1   \"memo.md\" [New]");

    // `:q` leaves nothing behind: nothing was opened, nothing made.
    assert_eq!(typed(&host, &mut tui, ":q<CR>"), Step::Quit(0));
    assert!(!rig.dir().join("memo.md").exists(), ":q made a file");

    // `:w` on an untouched new Buffer writes it empty, as Vim does.
    let (host, mut tui) = open(&rig, "memo.md");
    assert_eq!(typed(&host, &mut tui, ":w<CR>"), Step::Changed);
    assert_eq!(rig.disk("memo.md"), b"", "an empty file");
    assert_eq!(status(&mut tui), "memo.md  1:1  r1   written");
    assert_eq!(typed(&host, &mut tui, ":q<CR>"), Step::Quit(0));

    // And a file already there is opened, not announced.
    let (_host, mut tui) = open(&rig, "memo.md");
    assert_eq!(status(&mut tui), "memo.md  1:1  r1   ");
}

#[test]
fn typing_then_wq_makes_the_file_and_leaves() {
    let rig = Rig::new("new-file-wq");
    let (host, mut tui) = open(&rig, "memo.md");
    assert_eq!(typed(&host, &mut tui, "ihi<Esc>"), Step::Changed);
    assert!(!rig.dir().join("memo.md").exists(), "not until the write");
    assert_eq!(typed(&host, &mut tui, ":wq<CR>"), Step::Quit(0));
    assert_eq!(rig.disk("memo.md"), b"hi\n", "fixendofline writes the \\n");
}

#[test]
fn an_untouched_new_buffer_writes_nothing_and_leaves() {
    let rig = Rig::new("new-file-zz");
    let (host, mut tui) = open(&rig, "memo.md");
    // `:x` and `ZZ` write only what has changed; nothing has.
    assert_eq!(typed(&host, &mut tui, "ZZ"), Step::Quit(0));
    assert!(!rig.dir().join("memo.md").exists(), "ZZ made a file");
}

#[test]
fn a_missing_directory_is_made_on_the_way_to_the_file() {
    let rig = Rig::new("new-file-dir");
    let (host, mut tui) = open(&rig, "a/b/x");
    // The status says what it will be called; the word, the path.
    assert_eq!(status(&mut tui), "x  1:1  r1   \"a/b/x\" [New DIRECTORY]");
    assert_eq!(typed(&host, &mut tui, ":q<CR>"), Step::Quit(0));
    assert!(!rig.dir().join("a").exists(), ":q made a directory");

    let (host, mut tui) = open(&rig, "a/b/x");
    assert_eq!(typed(&host, &mut tui, "iy<Esc>:w<CR>"), Step::Changed);
    assert!(rig.dir().join("a/b").is_dir(), "the directories on the way");
    assert_eq!(rig.disk("a/b/x"), b"y\n");
    assert_eq!(
        status(&mut tui),
        "x  1:1  r3   written",
        "the Buffer is that file"
    );
}

#[test]
fn a_file_that_appeared_meanwhile_is_e13_until_the_bang() {
    let rig = Rig::new("new-file-e13");
    let (host, mut tui) = open(&rig, "memo.md");
    assert_eq!(typed(&host, &mut tui, "ihi<Esc>"), Step::Changed);
    // Somebody else writes that name between the open and the write.
    rig.file("memo.md", b"theirs\n");

    assert_eq!(typed(&host, &mut tui, ":w<CR>"), Step::Changed);
    assert!(status(&mut tui).ends_with(E13), "{}", status(&mut tui));
    assert_eq!(rig.disk("memo.md"), b"theirs\n", "theirs is untouched");

    assert_eq!(typed(&host, &mut tui, ":w!<CR>"), Step::Changed);
    assert_eq!(rig.disk("memo.md"), b"hi\n", "the bang writes over it");
    assert_eq!(status(&mut tui), "memo.md  1:2  r3   written");
}

#[test]
fn the_new_name_is_said_as_the_person_gave_it() {
    let rig = Rig::new("new-file-said");
    std::fs::create_dir(rig.dir().join("d")).unwrap();
    // The Client started in `d`, so `d/memo.md` was typed `memo.md`.
    let (host, mut tui, _) = editor(&rig, "d", Some("d/memo.md"), None);
    assert_eq!(status(&mut tui), "memo.md  1:1  r1   \"memo.md\" [New]");
    assert_eq!(typed(&host, &mut tui, "iz<Esc>:w<CR>"), Step::Changed);
    assert_eq!(rig.disk("d/memo.md"), b"z\n");
}

#[test]
fn the_line_of_the_command_line_is_where_vim_begins() {
    let rig = Rig::new("plus-line");
    rig.file("note", b"one\n  two\nthree\n");
    let at = |line| {
        let (_host, _tui, vim) = editor(&rig, "", Some("note"), line);
        vim.position()
    };
    // Counted from 1, on the line's first non-blank, as `+N` lands.
    assert_eq!(at(None), (0, 0), "the first line without one");
    assert_eq!(at(Some(1)), (0, 0));
    assert_eq!(at(Some(2)), (1, 2), "past the indent");
    assert_eq!(at(Some(3)), (2, 0));
    assert_eq!(at(Some(9)), (2, 0), "clamped to the last line");
}

#[test]
fn a_file_where_a_directory_is_wanted_is_e212() {
    let rig = Rig::new("new-file-e212");
    rig.file("note", b"first\n");
    // `note` is a file, so nothing can be made below it.
    let (host, mut tui) = open(&rig, "note/deep");
    assert_eq!(
        status(&mut tui),
        "deep  1:1  r1   \"note/deep\" [New DIRECTORY]"
    );
    assert_eq!(typed(&host, &mut tui, ":w<CR>"), Step::Changed);
    assert!(
        status(&mut tui).ends_with(&format!("{E212}: Unsupported")),
        "{}",
        status(&mut tui)
    );
    assert_eq!(rig.disk("note"), b"first\n", "the file is untouched");
}

#[test]
fn a_buffer_with_no_name_at_all_still_has_no_file_to_write() {
    let rig = Rig::new("new-file-none");
    let (host, mut tui, _) = editor(&rig, "", None, None);
    assert_eq!(status(&mut tui), "[No Name]  1:1  r1   ");
    assert_eq!(typed(&host, &mut tui, "ihi<Esc>:w<CR>"), Step::Changed);
    assert!(status(&mut tui).ends_with("E32: No file name"));

    // `:w NAME` makes it, as it always did, and names the Buffer.
    assert_eq!(typed(&host, &mut tui, ":w note<CR>"), Step::Changed);
    assert_eq!(rig.disk("note"), b"hi\n");
    assert_eq!(status(&mut tui), "note  1:2  r3   written");
}

#[test]
fn an_opened_line_at_an_unterminated_end_is_a_line_of_its_own() {
    let rig = Rig::new("new-file-eol");
    let (host, mut tui, vim) = editor(&rig, "", None, None);
    // Typed from nothing, the text has no final `\n`; `o` at its end
    // must both end that line and open the new one, as nvim holds
    // `["11", ""]`, so the cursor is on a line the text has.
    assert_eq!(typed(&host, &mut tui, "i11<Esc>o"), Step::Changed);
    assert_eq!(vim.text(), "11\n\n");
    assert_eq!(vim.position(), (1, 0));
    let shown = frame(&mut tui);
    assert_eq!(shown.lines[..2], ["11", ""]);
    assert_eq!(shown.cursor, (1, 0), "the frame's cursor is on the new row");
    assert_eq!(typed(&host, &mut tui, "<Esc>:w note<CR>"), Step::Changed);
    assert_eq!(rig.disk("note"), b"11\n\n", "two lines, as nvim writes");

    // Backspace on that empty line joins it back onto the first.
    assert_eq!(typed(&host, &mut tui, "a<BS><Esc>:w<CR>"), Step::Changed);
    assert_eq!(vim.text(), "11\n");
    assert_eq!(vim.position(), (0, 1));
    assert_eq!(rig.disk("note"), b"11\n");
}

#[test]
fn a_registered_file_is_recreated_after_a_move() {
    let rig = Rig::new("recreate-moved");
    rig.file("note", b"old\n");
    let (host, mut tui) = open(&rig, "note");
    typed(&host, &mut tui, "iX<Esc>");
    std::fs::rename(rig.dir().join("note"), rig.dir().join("old")).unwrap();
    typed(&host, &mut tui, ":w<CR>");
    assert_eq!(rig.disk("old"), b"old\n");
    assert_eq!(rig.disk("note"), b"Xold\n");
    assert!(status(&mut tui).ends_with("written"));
    assert_eq!(typed(&host, &mut tui, ":q<CR>"), Step::Quit(0));
}

#[test]
fn a_missing_parent_keeps_the_modified_draft_for_a_later_save() {
    let rig = Rig::new("recreate-parent");
    let parent = rig.dir().join("sub");
    std::fs::create_dir(&parent).unwrap();
    rig.file("sub/note", b"old\n");
    let (host, mut tui) = open(&rig, "sub/note");
    typed(&host, &mut tui, "iX<Esc>");
    std::fs::remove_dir_all(&parent).unwrap();
    for keys in ["ZZ", ":w<CR>"] {
        typed(&host, &mut tui, keys);
        assert!(status(&mut tui).ends_with(&format!("{E212}: Gone")));
        assert_eq!(frame(&mut tui).lines[0], "Xold");
        assert!(status(&mut tui).contains("[+]"));
    }
    std::fs::create_dir(&parent).unwrap();
    assert_eq!(typed(&host, &mut tui, "ZZ"), Step::Quit(0));
    assert_eq!(rig.disk("sub/note"), b"Xold\n");
}

#[test]
fn unreadable_source_names_the_file_and_preserves_the_draft() {
    let rig = Rig::new("unreadable-source");
    rig.file("note", b"old\n");
    rig.file("invalid", &[0xff]);
    let (host, mut tui) = open(&rig, "note");
    typed(&host, &mut tui, "iX<Esc>");
    for name in ["nosuchfile", "%", "invalid"] {
        typed(&host, &mut tui, &format!(":source {name}<CR>"));
        let message = format!("E484: Can't open file {name}");
        assert!(status(&mut tui).ends_with(&message));
        assert_eq!(frame(&mut tui).lines[0], "Xold");
    }
}

#[test]
fn sourcing_the_deleted_open_file_keeps_its_identity_for_write() {
    let rig = Rig::new("source-deleted-draft");
    rig.file("note", b"old\n");
    let (host, mut tui) = open(&rig, "note");
    typed(&host, &mut tui, "iX<Esc>");
    std::fs::remove_file(rig.dir().join("note")).unwrap();
    typed(&host, &mut tui, ":source note<CR>");
    assert!(status(&mut tui).ends_with("E484: Can't open file note"));
    assert_eq!(frame(&mut tui).lines[0], "Xold");
    typed(&host, &mut tui, ":w<CR>");
    assert_eq!(rig.disk("note"), b"Xold\n");
    assert_eq!(typed(&host, &mut tui, ":q<CR>"), Step::Quit(0));
}

#[test]
fn a_directory_replacing_a_file_is_reported_as_a_directory() {
    let rig = Rig::new("save-directory");
    rig.file("note", b"old\n");
    let (host, mut tui) = open(&rig, "note");
    typed(&host, &mut tui, "iX<Esc>");
    let path = rig.dir().join("note");
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    typed(&host, &mut tui, ":w note<CR>");
    assert!(status(&mut tui).ends_with("E502: \"note\" is a directory"));
    for keys in ["ZZ", ":w<CR>"] {
        typed(&host, &mut tui, keys);
        assert!(status(&mut tui).ends_with("E502: \"note\" is a directory"));
        assert_eq!(frame(&mut tui).lines[0], "Xold");
        assert!(path.is_dir());
    }
}

#[test]
fn a_missing_file_in_an_unwritable_directory_reports_the_denial() {
    use std::os::unix::fs::PermissionsExt as _;
    let rig = Rig::new("missing-unwritable");
    std::fs::create_dir(rig.dir().join("sub")).unwrap();
    rig.file("sub/note", b"old\n");
    let (host, mut tui) = open(&rig, "sub/note");
    typed(&host, &mut tui, "iX<Esc>");
    let dir = rig.dir().join("sub");
    std::fs::remove_file(dir.join("note")).unwrap();
    let mode = |bits| std::fs::Permissions::from_mode(bits);
    std::fs::set_permissions(&dir, mode(0o555)).unwrap();
    typed(&host, &mut tui, "ZZ");
    let row = status(&mut tui);
    std::fs::set_permissions(&dir, mode(0o755)).unwrap();
    assert!(row.ends_with(&format!("{E212}: Denied")), "{row}");
    assert_eq!(frame(&mut tui).lines[0], "Xold");
    assert!(!dir.join("note").exists());
}

const CHANGED: &str = concat!(
    "WARNING: The file has been changed since reading it!!! ",
    "(add ! to override)"
);

#[test]
fn an_outside_edit_survives_every_unforced_write() {
    for keys in [
        ":w<CR>",
        ":w plan<CR>",
        "ZZ",
        ":x<CR>",
        ":wq<CR>",
        ":wa<CR>",
        ":wqa<CR>",
    ] {
        let rig = Rig::new("guard-outside");
        rig.file("plan", b"plan\n");
        let (host, mut tui) = open(&rig, "plan");
        typed(&host, &mut tui, "ggOUSER LINE<Esc>");
        rig.file("plan", b"plan\nAGENT APPENDED\n");
        assert_ne!(typed(&host, &mut tui, keys), Step::Quit(0), "{keys}");
        let row = status(&mut tui);
        assert!(row.ends_with(CHANGED) && row.contains("[+]"), "{keys} {row}");
        assert_eq!(rig.disk("plan"), b"plan\nAGENT APPENDED\n");
        typed(&host, &mut tui, ":w!<CR>");
        assert_eq!(rig.disk("plan"), b"USER LINE\nplan\n");
        typed(&host, &mut tui, "A!<Esc>:w<CR>");
        assert_eq!(rig.disk("plan"), b"USER LINE!\nplan\n");
    }
}

#[test]
fn a_write_compares_file_identity_even_at_equal_size_and_time() {
    let rig = Rig::new("guard-identity");
    rig.file("plan", b"old\n");
    let (host, mut tui) = open(&rig, "plan");
    let path = rig.dir().join("plan");
    let time = path.metadata().unwrap().modified().unwrap();
    rig.file("next", b"new\n");
    let next = rig.dir().join("next");
    std::fs::File::open(&next).unwrap().set_modified(time).unwrap();
    std::fs::rename(next, path).unwrap();
    let mut reader = rig.client();
    let file = reader.resolve("/module/fs/root/plan").unwrap();
    assert_eq!(reader.read_all(file).unwrap(), b"new\n");
    typed(&host, &mut tui, "ix<Esc>:w<CR>");
    assert!(status(&mut tui).ends_with(CHANGED));
    assert_eq!(rig.disk("plan"), b"new\n");
}

#[test]
fn a_named_write_protects_existing_and_loaded_files() {
    for command in ["w", "x", "wq"] {
        let rig = Rig::new("guard-name");
        rig.file("u.txt", b"original\n");
        rig.file("b.txt", b"other\n");
        let (host, mut tui) = open(&rig, "u.txt");
        typed(&host, &mut tui, ":new<CR>iN<Esc>");
        for bang in ["", "!"] {
            typed(&host, &mut tui, &format!(":{command}{bang} u.txt<CR>"));
            assert!(
                status(&mut tui)
                    .ends_with("E139: File is loaded in another buffer"),
                "{command}{bang} {}",
                status(&mut tui)
            );
            assert_eq!(rig.disk("u.txt"), b"original\n");
        }
        typed(&host, &mut tui, &format!(":{command} b.txt<CR>"));
        assert!(status(&mut tui).ends_with(E13));
        assert_eq!(rig.disk("b.txt"), b"other\n");
        typed(&host, &mut tui, &format!(":{command}! b.txt<CR>"));
        assert_eq!(rig.disk("b.txt"), b"N\n");
    }
}

#[test]
fn a_deleted_buffer_releases_its_name_for_a_forced_write() {
    let rig = Rig::new("guard-deleted");
    rig.file("b.txt", b"other\n");
    let (host, mut tui) = open(&rig, "b.txt");
    typed(&host, &mut tui, ":new<CR>:bd b.txt<CR>iN<Esc>:w b.txt<CR>");
    assert!(status(&mut tui).ends_with(E13));
    assert_eq!(rig.disk("b.txt"), b"other\n");
    typed(&host, &mut tui, ":w! b.txt<CR>");
    assert!(status(&mut tui).starts_with("b.txt "), "{}", status(&mut tui));
    typed(&host, &mut tui, "A2<Esc>:w<CR>");
    assert_eq!(rig.disk("b.txt"), b"N2\n");
}

#[test]
fn a_named_write_and_quit_saves_the_unnamed_buffer_and_leaves() {
    for command in ["x", "wq"] {
        let rig = Rig::new("guard-named-quit");
        let (host, mut tui, _) = editor(&rig, "", None, None);
        let keys = format!("iN<Esc>:{command} out.txt<CR>");
        assert_eq!(typed(&host, &mut tui, &keys), Step::Quit(0));
        assert_eq!(rig.disk("out.txt"), b"N\n");
    }
}

#[test]
fn writing_a_copy_to_quit_keeps_a_modified_named_buffer() {
    for command in ["x", "wq"] {
        let rig = Rig::new("guard-quit-copy");
        rig.file("u.txt", b"original\n");
        let (host, mut tui) = open(&rig, "u.txt");
        let keys = format!("iX<Esc>:{command} out.txt<CR>");
        assert_ne!(typed(&host, &mut tui, &keys), Step::Quit(0));
        assert!(status(&mut tui).contains("E37: No write since last change"));
        assert_eq!(rig.disk("out.txt"), b"Xoriginal\n");
        assert_eq!(rig.disk("u.txt"), b"original\n");
    }
}

#[test]
fn a_range_and_a_missing_name_cannot_overwrite_another_loaded_buffer() {
    for existing in [false, true] {
        let rig = Rig::new("guard-loaded-path");
        if existing {
            rig.file("other", b"original\n");
        }
        let (host, mut tui) = open(&rig, "other");
        typed(&host, &mut tui, ":new<CR>iN<Esc>");
        for command in ["w", "1w", "1w!", "w!"] {
            typed(&host, &mut tui, &format!(":{command} ./other<CR>"));
            assert!(
                status(&mut tui)
                    .ends_with("E139: File is loaded in another buffer"),
                "{command} {}",
                status(&mut tui)
            );
        }
        if existing {
            assert_eq!(rig.disk("other"), b"original\n");
        } else {
            assert!(!rig.dir().join("other").exists());
        }
    }
}

#[test]
fn named_write_recreates_a_previously_resolved_file() {
    let rig = Rig::new("named-write-removed");
    rig.file("a", b"source\n");
    rig.file("b", b"other\n");
    let (host, mut tui) = open(&rig, "a");
    typed(&host, &mut tui, ":w b<CR>");
    assert!(status(&mut tui).ends_with(E13));
    std::fs::remove_file(rig.dir().join("b")).unwrap();
    typed(&host, &mut tui, ":w b<CR>");
    assert!(status(&mut tui).ends_with("written"), "{}", status(&mut tui));
    assert_eq!(rig.disk("b"), b"source\n");
}

#[test]
fn named_write_checks_the_current_kind_after_a_name_changes_kind() {
    let rig = Rig::new("named-write-kind");
    rig.file("a", b"source\n");
    rig.file("sub", b"file\n");
    let path = rig.dir().join("sub");
    let (host, mut tui) = open(&rig, "a");
    typed(&host, &mut tui, ":w sub<CR>");
    assert!(status(&mut tui).ends_with(E13));
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    for (cmd, code) in [(":w sub<CR>", "E17"), (":w! sub<CR>", "E502")] {
        typed(&host, &mut tui, cmd);
        assert!(
            status(&mut tui)
                .ends_with(&format!("{code}: \"sub\" is a directory"))
        );
    }
    let fresh = rig.dir().join("folder");
    std::fs::create_dir(&fresh).unwrap();
    typed(&host, &mut tui, ":w folder<CR>");
    assert!(status(&mut tui).ends_with("E17: \"folder\" is a directory"));
    std::fs::remove_dir(&fresh).unwrap();
    rig.file("folder", b"now a file\n");
    typed(&host, &mut tui, ":w folder<CR>");
    assert!(status(&mut tui).ends_with(E13));
    typed(&host, &mut tui, ":w! folder<CR>");
    assert_eq!(rig.disk("folder"), b"source\n");
    std::fs::remove_dir(path).unwrap();
    rig.file("sub", b"new file\n");
    typed(&host, &mut tui, ":w sub<CR>");
    assert!(status(&mut tui).ends_with(E13));
    typed(&host, &mut tui, ":w! sub<CR>");
    assert_eq!(rig.disk("sub"), b"source\n");
}

fn linked(rig: &Rig, hard: bool) {
    rig.file("u.txt", b"original\n");
    let alias = rig.dir().join("l.txt");
    if hard {
        std::fs::hard_link(rig.dir().join("u.txt"), alias).unwrap();
    } else {
        std::os::unix::fs::symlink("u.txt", alias).unwrap();
    }
}

#[test]
fn named_write_protects_other_loaded_files_through_links() {
    for hard in [true, false] {
        let rig = Rig::new("named-write-held-link");
        linked(&rig, hard);
        let (host, mut tui) = open(&rig, "u.txt");
        typed(&host, &mut tui, ":new<CR>iN<Esc>");
        for cmd in ["w!", "w", "1w!"] {
            typed(&host, &mut tui, &format!(":{cmd} l.txt<CR>"));
            assert!(
                status(&mut tui)
                    .ends_with("E139: File is loaded in another buffer")
            );
            assert_eq!(rig.disk("u.txt"), b"original\n");
        }
    }
}

#[test]
fn named_write_through_own_link_publishes_the_same_buffer() {
    for hard in [true, false] {
        let rig = Rig::new("named-write-own-link");
        linked(&rig, hard);
        let (host, mut tui) = open(&rig, "u.txt");
        typed(&host, &mut tui, "iX<Esc>:w l.txt<CR>");
        assert_eq!(rig.disk("l.txt"), b"Xoriginal\n");
        typed(&host, &mut tui, "AY<Esc>:w! l.txt<CR>AZ<Esc>:w<CR>");
        assert_eq!(rig.disk("u.txt"), b"XoriginalYZ\n");
        assert_eq!(rig.disk("l.txt"), rig.disk("u.txt"));
        assert_eq!(typed(&host, &mut tui, ":q<CR>"), Step::Quit(0));
    }
}

#[test]
fn unforced_write_reports_a_file_made_read_only() {
    use std::os::unix::fs::PermissionsExt as _;
    let rig = Rig::new("named-write-chmod");
    rig.file("u.txt", b"original\n");
    let (host, mut tui) = open(&rig, "u.txt");
    let path = rig.dir().join("u.txt");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o444))
        .unwrap();
    typed(&host, &mut tui, "iX<Esc>:w<CR>");
    assert!(
        status(&mut tui)
            .ends_with("E505: \"u.txt\" is read-only (add ! to override)")
    );
    assert_eq!(rig.disk("u.txt"), b"original\n");
    typed(&host, &mut tui, ":w!<CR>");
    assert_eq!(rig.disk("u.txt"), b"Xoriginal\n");
}

#[test]
fn opening_an_alias_shows_the_original_modified_buffer() {
    for hard in [false, true] {
        let rig = Rig::new("open-own-alias");
        linked(&rig, hard);
        let (host, mut tui) = open(&rig, "u.txt");
        typed(&host, &mut tui, "iX<Esc>:split l.txt<CR>");
        assert_eq!(frame(&mut tui).lines[0].trim_end(), "Xoriginal");
        assert!(status(&mut tui).starts_with("u.txt "), "{}", status(&mut tui));
        typed(&host, &mut tui, ":e ./l.txt<CR>AY<Esc>:w l.txt<CR>");
        assert_eq!(rig.disk("u.txt"), b"XoriginalY\n");
    }
}

#[test]
fn own_file_wins_when_another_loaded_name_now_aliases_it() {
    let rig = Rig::new("changed-alias");
    rig.file("first", b"first\n");
    rig.file("other", b"other\n");
    let (host, mut tui) = open(&rig, "other");
    typed(&host, &mut tui, ":e first<CR>iX<Esc>");
    let other = rig.dir().join("other");
    std::fs::remove_file(&other).unwrap();
    std::os::unix::fs::symlink("first", other).unwrap();
    typed(&host, &mut tui, ":w other<CR>");
    assert_eq!(rig.disk("first"), b"Xfirst\n");
}

#[test]
fn owner_without_write_access_is_refused_even_if_group_can_write() {
    use std::os::unix::fs::PermissionsExt as _;
    let rig = Rig::new("owner-write-access");
    rig.file("u.txt", b"original\n");
    let (host, mut tui) = open(&rig, "u.txt");
    let path = rig.dir().join("u.txt");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o464))
        .unwrap();
    typed(&host, &mut tui, "iX<Esc>:w<CR>");
    assert!(status(&mut tui).contains("E505: \"u.txt\" is read-only"));
    assert_eq!(rig.disk("u.txt"), b"original\n");
    typed(&host, &mut tui, ":w!<CR>");
    assert_eq!(rig.disk("u.txt"), b"Xoriginal\n");
}

#[test]
fn opening_an_alias_in_another_client_keeps_the_shared_source() {
    let rig = Rig::new("peer-open-alias");
    linked(&rig, true);
    let (host, mut tui) = open(&rig, "u.txt");
    typed(&host, &mut tui, "iX<Esc>");
    let (peer, mut view) = open(&rig, "l.txt");
    assert!(status(&mut view).starts_with("u.txt "), "{}", status(&mut view));
    assert_eq!(frame(&mut view).lines[0], "Xoriginal");
    typed(&peer, &mut view, "AY<Esc>:w l.txt<CR>");
    assert_eq!(rig.disk("u.txt"), b"XoriginalY\n");
}

fn open_relinked_file(
    rig: &Rig,
    loaded: &str,
    target: &str,
    relink: impl FnOnce(),
) {
    let (host, mut tui, vim) = editor(rig, "", Some(loaded), None);
    assert_eq!(vim.text(), "first\n");
    relink();
    typed(&host, &mut tui, &format!(":e {target}<CR>"));
    assert_eq!(vim.text(), "second\n");
    typed(&host, &mut tui, "AX<Esc>:w!<CR>");
    assert_eq!(rig.disk(target), b"secondX\n");
    typed(&host, &mut tui, ":b #<CR>");
    assert_eq!(vim.text(), "first\n");
}

#[test]
fn opening_a_file_after_its_directory_link_moves() {
    let rig = Rig::new("alias-directory-switch");
    for dir in ["v1", "v2"] {
        std::fs::create_dir(rig.dir().join(dir)).unwrap();
    }
    rig.file("v1/conf", b"first\n");
    rig.file("v2/conf", b"second\n");
    let link = rig.dir().join("cur");
    std::os::unix::fs::symlink("v1", &link).unwrap();
    open_relinked_file(&rig, "cur/conf", "v2/conf", || {
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink("v2", link).unwrap();
    });
}

#[test]
fn opening_a_file_after_its_symbolic_link_moves() {
    let rig = Rig::new("alias-symlink-switch");
    rig.file("first", b"first\n");
    rig.file("second", b"second\n");
    let link = rig.dir().join("link");
    std::os::unix::fs::symlink("first", &link).unwrap();
    open_relinked_file(&rig, "link", "second", || {
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink("second", link).unwrap();
    });
}

#[test]
fn opening_a_file_after_its_hard_link_moves() {
    let rig = Rig::new("alias-hardlink-switch");
    rig.file("first", b"first\n");
    rig.file("second", b"second\n");
    let link = rig.dir().join("first");
    open_relinked_file(&rig, "first", "second", || {
        std::fs::remove_file(&link).unwrap();
        std::fs::hard_link(rig.dir().join("second"), link).unwrap();
    });
}

#[test]
fn a_relinked_source_cannot_write_to_another_loaded_file() {
    let rig = Rig::new("alias-write-relinked");
    rig.file("u.txt", b"first\n");
    rig.file("b.txt", b"second\n");
    let (host, mut tui, vim) = editor(&rig, "", Some("b.txt"), None);
    typed(&host, &mut tui, ":e u.txt<CR>iX<Esc>");
    let source = rig.dir().join("u.txt");
    std::fs::remove_file(&source).unwrap();
    std::fs::hard_link(rig.dir().join("b.txt"), source).unwrap();
    typed(&host, &mut tui, ":w! b.txt<CR>");
    assert!(
        status(&mut tui).ends_with("E139: File is loaded in another buffer")
    );
    assert_eq!(rig.disk("b.txt"), b"second\n");
    assert_eq!(vim.text(), "Xfirst\n");
}
