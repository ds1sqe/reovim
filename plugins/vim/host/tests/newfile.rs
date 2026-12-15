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
    typed(&host, &mut tui, "AX<Esc>:w<CR>");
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

#[test]
fn moved_file_is_distinct_when_the_old_path_now_names_another_file() {
    let rig = Rig::new("moved-old-path");
    rig.file("u.txt", b"first\n");
    let (host, mut tui, vim) = editor(&rig, "", Some("u.txt"), None);
    std::fs::rename(rig.dir().join("u.txt"), rig.dir().join("moved")).unwrap();
    rig.file("u.txt", b"second\n");
    typed(&host, &mut tui, ":e moved<CR>");
    assert!(status(&mut tui).starts_with("moved "));
    assert_eq!(vim.text(), "first\n");
    typed(&host, &mut tui, "AX<Esc>:w<CR>");
    assert_eq!(rig.disk("moved"), b"firstX\n");
    assert_eq!(rig.disk("u.txt"), b"second\n");
}

fn outside(keys: &str) {
    let rig = Rig::new(std::thread::current().name().unwrap());
    std::fs::create_dir(rig.dir().join("sub")).unwrap();
    rig.file("u.txt", b"u.txt\nsecond\n");
    let (host, mut tui, vim) = editor(&rig, "", Some("u.txt"), None);
    rig.file("replacement", b"outside\nlonger\n");
    std::fs::rename(rig.dir().join("replacement"), rig.dir().join("u.txt"))
        .unwrap();
    typed(&host, &mut tui, keys);
    assert_eq!(vim.text(), "outside\nlonger\n", "{keys}");
    assert!(!status(&mut tui).contains("[+]"));
    std::fs::hard_link(rig.dir().join("u.txt"), rig.dir().join("alias"))
        .unwrap();
    typed(&host, &mut tui, ":e alias<CR>");
    assert!(status(&mut tui).starts_with("u.txt "));
    typed(&host, &mut tui, "u");
    assert_eq!(vim.text(), "u.txt\nsecond\n");
}

#[test]
fn outside_edit() {
    outside(":e<CR>");
}

#[test]
fn outside_named() {
    for path in ["u.txt", "./u.txt", "sub/../u.txt", "/u.txt"] {
        outside(&format!(":e {path}<CR>"));
    }
}

#[test]
fn outside_split() {
    outside(":sp u.txt<CR>");
}

#[test]
fn outside_file_jump() {
    outside("gF");
}

#[test]
fn outside_checktime() {
    outside(":checktime<CR>");
}

#[test]
fn outside_dirty() {
    let rig = Rig::new("outside-dirty");
    rig.file("u.txt", b"one\ntwo\n");
    let (host, mut tui, vim) = editor(&rig, "", Some("u.txt"), None);
    typed(&host, &mut tui, "jAX<Esc>");
    rig.file("u.txt", b"outside\nnew\n");
    for keys in [":e<CR>", ":e ./u.txt<CR>"] {
        typed(&host, &mut tui, keys);
        assert_eq!(
            vim.message(),
            "E37: No write since last change (add ! to override)"
        );
        assert_eq!(vim.text(), "one\ntwoX\n");
    }
    typed(&host, &mut tui, ":checktime<CR>");
    assert_eq!(
        vim.message(),
        concat!(
            "W12: Warning: File \"u.txt\" has changed and the buffer ",
            "was changed in Vim as well"
        )
    );
    assert_eq!(vim.text(), "one\ntwoX\n");
    typed(&host, &mut tui, "u");
    assert_eq!(vim.text(), "one\ntwo\n");
}

#[test]
fn outside_forced_reload_keeps_line_and_rearms_write_guard() {
    let rig = Rig::new("outside-force");
    rig.file("u.txt", b"a\nb\n");
    let (host, mut tui, vim) = editor(&rig, "", Some("u.txt"), None);
    typed(&host, &mut tui, "jAX<Esc>");
    rig.file("u.txt", b"outside\nnew\n");
    typed(&host, &mut tui, ":w<CR>");
    assert!(vim.message().contains("changed since reading"));
    typed(&host, &mut tui, ":e!<CR>");
    assert_eq!(vim.text(), "outside\nnew\n");
    assert_eq!(vim.position().0, 1);
    assert!(!status(&mut tui).contains("[+]"));
    typed(&host, &mut tui, "AY<Esc>:w<CR>");
    assert_eq!(rig.disk("u.txt"), b"outside\nnewY\n");
}

#[test]
fn outside_force_unchanged_disk_is_undoable() {
    let rig = Rig::new("force-unchanged");
    rig.file("u.txt", b"base\n");
    let (host, mut tui, vim) = editor(&rig, "", Some("u.txt"), None);
    typed(&host, &mut tui, "AX<Esc>:e! u.txt<CR>");
    assert_eq!(vim.text(), "base\n");
    typed(&host, &mut tui, "u");
    assert_eq!(vim.text(), "baseX\n");
}

#[test]
fn outside_hidden_and_current() {
    let rig = Rig::new("outside-hidden");
    rig.file("u.txt", b"first\n");
    rig.file("b.txt", b"second\n");
    let (host, mut tui, vim) = editor(&rig, "", Some("u.txt"), None);
    typed(&host, &mut tui, ":e b.txt<CR>");
    rig.file("u.txt", b"new first\n");
    rig.file("b.txt", b"new second\n");
    typed(&host, &mut tui, ":checktime<CR>");
    assert_eq!(vim.text(), "new second\n");
    assert_eq!(vim.message(), "\"b.txt\" changed on disk, reloaded");
    typed(&host, &mut tui, ":b #<CR>");
    assert_eq!(vim.text(), "new first\n");
}

fn abandoned(close: &str, route: &str, write: &str) {
    let rig = Rig::new(std::thread::current().name().unwrap());
    rig.file("a", b"keep\n");
    rig.file("b", b"original\n");
    let (host, mut tui, vim) = editor(&rig, "", Some("a"), None);
    typed(&host, &mut tui, "iA<Esc>:e b<CR>iX<Esc>");
    assert_eq!(vim.text(), "Xoriginal\n");
    typed(&host, &mut tui, close);
    assert_eq!(vim.text(), "Akeep\n");
    let (host, mut tui) = if route == "peer" {
        open(&rig, "b")
    } else {
        typed(&host, &mut tui, route);
        (host, tui)
    };
    let line = frame(&mut tui).lines[0].clone();
    let row = status(&mut tui);
    typed(&host, &mut tui, write);
    assert_eq!(rig.disk("b"), b"original\n", "{close} {route} {write}");
    assert_eq!(line, "original");
    assert!(!row.contains("[+]"), "{row}");
}

macro_rules! abandonment {
    ($name:ident, $close:literal, $route:literal) => {
        mod $name {
            #[test]
            fn write() {
                super::abandoned($close, $route, ":w<CR>");
            }

            #[test]
            fn exit() {
                super::abandoned($close, $route, ":x<CR>");
            }

            #[test]
            fn write_all() {
                super::abandoned($close, $route, ":wa<CR>");
            }

            #[test]
            fn write_quit_all() {
                super::abandoned($close, $route, ":wqa<CR>");
            }
        }
    };
}

abandonment!(abandoned_quit_edit, ":q!<CR>", ":e b<CR>");
abandonment!(abandoned_quit_alternate, ":q!<CR>", "<C-^>");
abandonment!(abandoned_quit_peer, ":q!<CR>", "peer");
abandonment!(abandoned_delete_edit, ":bd!<CR>", ":e b<CR>");
abandonment!(abandoned_delete_alternate, ":bd!<CR>", "<C-^>");
abandonment!(abandoned_delete_peer, ":bd!<CR>", "peer");

#[test]
fn abandoned_quit_preserves_a_later_peer_edit() {
    let rig = Rig::new("quit-peer");
    rig.file("a", b"keep\n");
    let (host, mut tui) = open(&rig, "a");
    typed(&host, &mut tui, "iA<Esc>");
    let (peer, mut other) = open(&rig, "a");
    typed(&peer, &mut other, "iB<Esc>");
    assert_eq!(typed(&host, &mut tui, ":q!<CR>"), Step::Quit(0));
    let (_, mut check) = open(&rig, "a");
    assert_eq!(frame(&mut check).lines[0], "BAkeep");
    typed(&peer, &mut other, ":w<CR>");
    assert_eq!(rig.disk("a"), b"BAkeep\n");
}

#[test]
fn abandoned_quit_keeps_the_edit_inherited_from_a_peer() {
    let rig = Rig::new("quit-inherited");
    rig.file("a", b"keep\n");
    let (peer, mut other) = open(&rig, "a");
    typed(&peer, &mut other, "iB<Esc>");
    let (host, mut tui) = open(&rig, "a");
    typed(&host, &mut tui, "iA<Esc>");
    assert_eq!(frame(&mut tui).lines[0], "ABkeep");
    assert_eq!(typed(&host, &mut tui, ":q!<CR>"), Step::Quit(0));
    let (_, mut check) = open(&rig, "a");
    assert_eq!(frame(&mut check).lines[0], "Bkeep");
    typed(&peer, &mut other, ":w<CR>");
    assert_eq!(rig.disk("a"), b"Bkeep\n");
}

#[test]
fn outside_reopening_a_retired_draft_checks_the_shared_buffer() {
    let rig = Rig::new("outside-retired");
    rig.file("a", b"first\n");
    rig.file("b", b"second\n");
    let (host, mut tui, vim) = editor(&rig, "", Some("a"), None);
    typed(&host, &mut tui, ":e b<CR>:bd<CR>");
    assert_eq!(vim.text(), "first\n");
    rig.file("b", b"new second\n");
    typed(&host, &mut tui, ":e b<CR>");
    assert_eq!(vim.text(), "new second\n");
}

#[test]
fn abandoned_quit_all_restores_hidden_and_current_files() {
    let rig = Rig::new("quit-all-restore");
    rig.file("a", b"first\n");
    rig.file("b", b"second\n");
    let (host, mut tui) = open(&rig, "a");
    typed(&host, &mut tui, "iA<Esc>:e b<CR>iB<Esc>");
    assert_eq!(typed(&host, &mut tui, ":qa!<CR>"), Step::Quit(0));
    for (file, text) in [("a", "first"), ("b", "second")] {
        let (_, mut view) = open(&rig, file);
        assert_eq!(frame(&mut view).lines[0], text);
        assert!(!status(&mut view).contains("[+]"));
    }
}

#[test]
fn abandoned_quit_reports_a_shared_change_on_return() {
    let rig = Rig::new("quit-peer-return");
    rig.file("a", b"first\n");
    rig.file("b", b"second\n");
    let (host, mut tui, vim) = editor(&rig, "", Some("a"), None);
    typed(&host, &mut tui, "iA<Esc>:e b<CR>iB<Esc>");
    let (peer, mut other) = open(&rig, "b");
    typed(&peer, &mut other, "iC<Esc>");
    typed(&host, &mut tui, ":q!<CR>");
    assert_eq!(vim.text(), "Afirst\n");
    assert_eq!(vim.message(), "\"b\" kept: changed by another client");
    let (_, mut view) = open(&rig, "b");
    assert_eq!(frame(&mut view).lines[0], "CBsecond");
}

#[test]
fn abandoned_quit_waits_before_following_a_hidden_change() {
    let rig = Rig::new("quit-pending");
    rig.file("hidden", b"hide\n");
    rig.file("a", b"first\n");
    let (host, mut tui, vim) = editor(&rig, "", Some("a"), None);
    frame(&mut tui);
    typed(&host, &mut tui, ":e hidden<CR>x:e a<CR>");
    let scope = host.wire().frame_scope();
    rig.hold_flush(true);
    reovim_rig::typed(&mut tui, "iA<Esc>");
    for _ in 0..8 {
        host.poll_owned();
    }
    let step = reovim_rig::typed(&mut tui, ":q!<CR>");
    rig.hold_flush(false);
    assert_ne!(step, Step::Quit(0));
    assert_eq!(
        vim.message(),
        "Cannot discard while a flush or save is pending"
    );
    drop(scope);
    for _ in 0..32 {
        host.poll_owned();
        host.serve();
        tui.tick().unwrap();
        frame(&mut tui);
    }
    assert_ne!(typed(&host, &mut tui, ":q!<CR>"), Step::Quit(0));
    assert_eq!(vim.text(), "ide\n");
    assert!(vim.message().starts_with("E162:"));
    let (_, mut view) = open(&rig, "a");
    assert_eq!(frame(&mut view).lines[0], "first");
}

#[test]
fn outside_same_bytes_rearm_the_write_guard() {
    let rig = Rig::new("outside-replaced");
    rig.file("a", b"original\n");
    let (host, mut tui) = open(&rig, "a");
    rig.file("tmp", b"original\n");
    std::fs::rename(rig.dir().join("tmp"), rig.dir().join("a")).unwrap();
    typed(&host, &mut tui, ":checktime<CR>AX<Esc>:w<CR>");
    assert_eq!(rig.disk("a"), b"originalX\n");
}

#[test]
fn abandoned_delete_reports_a_shared_change_on_return() {
    let rig = Rig::new("delete-peer-return");
    rig.file("a", b"first\n");
    rig.file("b", b"second\n");
    let (host, mut tui, vim) = editor(&rig, "", Some("a"), None);
    typed(&host, &mut tui, ":e b<CR>iB<Esc>");
    let (peer, mut other) = open(&rig, "b");
    typed(&peer, &mut other, "iC<Esc>");
    typed(&host, &mut tui, ":bd!<CR>");
    assert_eq!(vim.text(), "first\n");
    assert_eq!(vim.message(), "\"b\" kept: changed by another client");
}

#[test]
fn forced_exit_leaves_a_pending_flush_alone() {
    for keys in [":qa!<CR>", ":q!<CR>", "ZQ"] {
        let rig = Rig::new("quit-busy");
        rig.file("a", b"first\n");
        let (host, mut tui, vim) = editor(&rig, "", Some("a"), None);
        frame(&mut tui);
        let scope = host.wire().frame_scope();
        rig.hold_flush(true);
        reovim_rig::typed(&mut tui, "iA<Esc>");
        for _ in 0..8 {
            host.poll_owned();
        }
        let step = reovim_rig::typed(&mut tui, keys);
        assert_eq!(step, Step::Quit(0), "{keys}: {}", vim.message());
        assert_eq!(
            vim.take_exit_warning().as_deref(),
            Some("Changes to \"a\" may remain on the server")
        );
        drop(scope);
        rig.hold_flush(false);
        let (_, mut peer) = open(&rig, "a");
        assert_eq!(frame(&mut peer).lines[0], "Afirst");
        assert_eq!(rig.disk("a"), b"first\n");
    }
}

#[test]
fn abandoned_edits_are_not_redo_targets() {
    for close in [":q!<CR>", ":bd!<CR>"] {
        let rig = Rig::new("abandon-redo");
        rig.file("a", b"keep\n");
        rig.file("b", b"original\n");
        let (host, mut tui) = open(&rig, "a");
        typed(&host, &mut tui, "iA<Esc>:e b<CR>iX<Esc>");
        typed(&host, &mut tui, close);
        typed(&host, &mut tui, ":e b<CR><C-r>");
        assert_eq!(reovim_rig::said(&mut tui), "Already at newest change");
        assert!(!status(&mut tui).contains("[+]"));
        typed(&host, &mut tui, ":w<CR>");
        assert_eq!(rig.disk("b"), b"original\n");
        typed(&host, &mut tui, "iZ<Esc>u<C-r>");
        assert_eq!(frame(&mut tui).lines[0], "Zoriginal");
    }
}

#[test]
fn outside_force_restores_the_inherited_head() {
    let rig = Rig::new("force-inherited");
    rig.file("a", b"keep\n");
    let (peer, mut other) = open(&rig, "a");
    typed(&peer, &mut other, "iB<Esc>");
    let (host, mut tui) = open(&rig, "a");
    typed(&host, &mut tui, "iA<Esc>:e!<CR>");
    assert_eq!(frame(&mut tui).lines[0], "Bkeep");
    assert!(status(&mut tui).contains("[+]"));
    assert!(!reovim_rig::said(&mut tui).contains("W12"));
    typed(&peer, &mut other, ":w<CR>");
    assert_eq!(rig.disk("a"), b"Bkeep\n");
}

fn failed_refresh(reason: &str, change: impl Fn(&std::path::Path)) {
    for command in [":checktime<CR>", ":e<CR>", ":e!<CR>"] {
        let rig = Rig::new(std::thread::current().name().unwrap());
        rig.file("plan", b"keep\n");
        let (host, mut tui) = open(&rig, "plan");
        change(&rig.dir().join("plan"));
        typed(&host, &mut tui, command);
        let row = reovim_rig::said(&mut tui);
        assert!(row.contains("plan") && row.contains(reason), "{row:?}");
        assert!(!row.contains("Client"));
        assert!(!status(&mut tui).contains("stale"));
        assert_eq!(frame(&mut tui).lines[0], "keep");
        typed(&host, &mut tui, "iB<Esc>:w<CR>");
        assert_eq!(frame(&mut tui).lines[0], "Bkeep");
        if reason == "gone" {
            assert_eq!(rig.disk("plan"), b"Bkeep\n");
        }
    }
}

#[test]
fn outside_removed_file_can_be_recreated() {
    failed_refresh("gone", |path| std::fs::remove_file(path).unwrap());
}

#[test]
fn outside_oversized_file_keeps_the_draft_editable() {
    failed_refresh("too large", |path| {
        std::fs::File::create(path).unwrap().set_len(80 << 20).unwrap();
    });
}

#[cfg(unix)]
#[test]
fn outside_unreadable_file_keeps_the_draft_editable() {
    use std::os::unix::fs::PermissionsExt;
    failed_refresh("permission denied", |path| {
        let mode = std::fs::Permissions::from_mode(0o000);
        std::fs::set_permissions(path, mode).unwrap();
    });
}

#[test]
fn outside_forced_write_saves_a_stale_insert_after_peer_quit() {
    for write in [":w!", ":wa!", ":wq!", ":x!"] {
        let rig = Rig::new("forced-write");
        rig.file("t", b"tee\n");
        let (peer, mut other) = open(&rig, "t");
        typed(&peer, &mut other, "ix<Esc>");
        let (host, mut tui) = open(&rig, "t");
        typed(&host, &mut tui, "iy");
        assert_eq!(typed(&peer, &mut other, ":q!<CR>"), Step::Quit(0));
        typed(&host, &mut tui, "<Esc>:w<CR>");
        assert_eq!(rig.disk("t"), b"tee\n");
        assert_eq!(frame(&mut tui).lines[0], "yxtee");
        let warning = reovim_rig::said(&mut tui);
        let step = typed(&host, &mut tui, &format!("{write}<CR>"));
        assert_eq!(rig.disk("t"), b"yxtee\n", "{write} {}", status(&mut tui));
        assert!(warning.contains(":w!") && warning.contains(":e!"));
        if matches!(write, ":wq!" | ":x!") {
            assert_eq!(step, Step::Quit(0));
            continue;
        }
        assert!(!status(&mut tui).contains("stale"));
        typed(&host, &mut tui, "u");
        assert_eq!(frame(&mut tui).lines[0], "tee");
    }
}

#[test]
fn abandoned_unflushed_text_is_not_reported_as_kept() {
    let rig = Rig::new("discard-unflushed");
    rig.file("a", b"first\n");
    rig.file("b", b"second\n");
    let (host, mut tui, vim) = editor(&rig, "", Some("a"), None);
    typed(&host, &mut tui, ":e b<CR>iB");
    let (peer, mut other) = open(&rig, "b");
    typed(&peer, &mut other, "iC<Esc>");
    typed(&host, &mut tui, "<Esc>:bd!<CR>");
    assert_eq!(vim.text(), "first\n");
    assert!(!vim.message().contains("kept"), "{}", vim.message());
    typed(&peer, &mut other, ":w<CR>");
    assert_eq!(rig.disk("b"), b"Csecond\n");
}

fn rescue_copy(local: bool) {
    let rig = Rig::new(if local { "rescue-stale" } else { "rescue-behind" });
    rig.file("t", b"tee\n");
    let (peer, mut other) = open(&rig, "t");
    let (host, mut tui, vim) = editor(&rig, "", Some("t"), None);
    if local {
        typed(&host, &mut tui, "iy");
    }
    typed(&peer, &mut other, "ix<Esc>");
    if local {
        typed(&host, &mut tui, "<Esc>");
    }
    let expected = if local { "ytee\n" } else { "tee\n" };
    for (write, name) in [(":w", "a"), (":w!", "b")] {
        typed(&host, &mut tui, &format!("{write} {name}<CR>"));
        assert_eq!(rig.disk(name), expected.as_bytes());
        assert_eq!(vim.text(), expected);
        assert_eq!(rig.disk("t"), b"tee\n");
    }
    typed(&host, &mut tui, ":w a<CR>");
    assert_eq!(vim.message(), E13);
    rig.file("c", b"old");
    typed(&host, &mut tui, ":w! c<CR>");
    assert_eq!(rig.disk("c"), expected.as_bytes());
    typed(&host, &mut tui, ":w<CR>");
    assert!(vim.message().starts_with("W12:"), "{}", vim.message());
    typed(&host, &mut tui, ":e!<CR>");
    assert_eq!(vim.text(), "xtee\n");
}

#[test]
fn rescue_stale_file() {
    rescue_copy(true);
}

#[test]
fn rescue_behind_file() {
    rescue_copy(false);
}

#[test]
fn rescue_idle_client_can_only_reload() {
    let rig = Rig::new("rescue-idle");
    rig.file("t", b"tee\n");
    let (peer, mut other) = open(&rig, "t");
    let (host, mut tui, vim) = editor(&rig, "", Some("t"), None);
    typed(&peer, &mut other, "ix<Esc>");
    for write in [":w<CR>", ":w!<CR>"] {
        typed(&host, &mut tui, write);
        assert_eq!(
            vim.message(),
            "W12: changed in another Client. :e! takes theirs"
        );
        assert_eq!(rig.disk("t"), b"tee\n");
    }
    typed(&host, &mut tui, ":e!<CR>");
    assert_eq!(vim.text(), "xtee\n");
}

fn rescue_only(bytes: &[u8], reason: &str) {
    let rig = Rig::new(&format!("rescue-{}", bytes.len()));
    rig.file("t", bytes);
    let (peer, mut other) = open(&rig, "t");
    let (host, mut tui, vim) = editor(&rig, "", Some("t"), None);
    typed(&host, &mut tui, "iy");
    typed(&peer, &mut other, "ix<Esc>");
    typed(&host, &mut tui, "<Esc>:w<CR>");
    let warning = vim.message();
    assert!(
        warning.contains(":w NAME") && warning.contains(":e!"),
        "{warning}"
    );
    assert!(!warning.contains(":w!"));
    typed(&host, &mut tui, ":w!<CR>");
    assert!(vim.message().contains(reason), "{}", vim.message());
    typed(&host, &mut tui, ":w copy<CR>");
    assert_eq!(vim.message(), "written");
    assert!(rig.disk("copy").iter().eq(b"y".iter().chain(with_eol(bytes))));
    assert!(rig.disk("t").iter().eq(bytes));
}

#[test]
fn rescue_invalid_utf8() {
    rescue_only(b"te\xffe\nl2\n", "UTF-8");
}

#[test]
fn rescue_invalid_utf8_across_chunks() {
    rescue_only(&[b"tee\n".as_slice(), &vec![255; 70_000]].concat(), "UTF-8");
}

#[test]
fn rescue_beyond_a_wire_frame() {
    let mut bytes = b"tee\n".to_vec();
    bytes.resize(17 << 20, b'a');
    bytes.push(b'\n');
    rescue_only(&bytes, "too large");
}

#[test]
fn rescue_overwrite_undo_includes_the_final_newline() {
    let rig = Rig::new("rescue-eol");
    rig.file("t", b"tee");
    let (peer, mut other) = open(&rig, "t");
    let (host, mut tui, vim) = editor(&rig, "", Some("t"), None);
    typed(&host, &mut tui, "iy");
    typed(&peer, &mut other, "ix<Esc>");
    typed(&host, &mut tui, "<Esc>:w!<CR>");
    assert_eq!(rig.disk("t"), b"ytee\n");
    typed(&host, &mut tui, "u");
    assert_eq!(vim.text(), "xtee");
}

/// The rig calls the observer after dispatch, before returning the reply.
/// Let the other Client edit at that point, with the writer still waiting.
fn edit_during_copy(
    rig: &Rig,
    peer: Rc<Host>,
    other: Tui,
    keys: &'static str,
) -> Rc<std::cell::Cell<bool>> {
    use reovim_fs_api::{creation, fs};
    use reovim_kernel_interface::Op;
    use std::cell::Cell;
    let ran = Rc::new(Cell::new(false));
    let edited = ran.clone();
    let other = Cell::new(Some((peer, other)));
    rig.observe(move |op| {
        let Op::Call { api, method: 0, .. } = op else { return };
        if ![fs::hash(), creation::hash()].contains(api) {
            return;
        }
        let Some((peer, mut tui)) = other.take() else { return };
        typed(&peer, &mut tui, keys);
        edited.set(true);
    });
    ran
}

#[test]
fn copy_survives_a_peer_edit_during_creation() {
    for command in [":w copy<CR>", ":w! copy<CR>"] {
        let rig = Rig::new("copy-race");
        rig.file("t", b"tee\n");
        let (peer, other) = open(&rig, "t");
        let (host, mut tui, vim) = editor(&rig, "", Some("t"), None);
        let edited = edit_during_copy(&rig, peer, other, "ix<Esc>");
        typed(&host, &mut tui, command);
        assert!(edited.get());
        assert_eq!(rig.disk("copy"), b"tee\n");
        assert_eq!(vim.message(), "written");
        typed(&host, &mut tui, ":e!<CR>");
        assert_eq!(vim.text(), "xtee\n");
    }
}

fn mounted_copy_race(paged: bool) {
    let rig = Rig::new(if paged { "paged-copy-race" } else { "hex-copy-race" });
    rig.load("hex", reovim_module_hex::boot("")).unwrap();
    rig.file("t", &[0, 255, 65, 46]);
    if paged {
        std::fs::OpenOptions::new()
            .write(true)
            .open(rig.dir().join("t"))
            .unwrap()
            .set_len(100_000_000)
            .unwrap();
    }
    let (peer, mut other) = open(&rig, "t");
    let (host, mut tui, vim) = editor(&rig, "", Some("t"), None);
    typed(&peer, &mut other, ":mount hex<CR>");
    typed(&host, &mut tui, ":mount hex<CR>");
    let edited = edit_during_copy(&rig, peer, other, "11lrB");
    typed(&host, &mut tui, ":w copy<CR>");
    assert!(edited.get());
    assert!(!rig.dir().join("copy").exists(), "{}", vim.message());
    assert!(vim.message().contains("Stale"), "{}", vim.message());
}

#[test]
fn copy_refuses_a_changed_hex_source_before_installing() {
    mounted_copy_race(false);
}

#[test]
fn copy_refuses_a_changed_paged_source_before_installing() {
    mounted_copy_race(true);
}

#[test]
fn copy_range_beyond_one_frame() {
    let rig = Rig::new("copy-range");
    let mut bytes = b"tee\n".to_vec();
    bytes.resize(17 << 20, b'a');
    rig.file("t", &bytes);
    let (peer, mut other) = open(&rig, "t");
    let (host, mut tui, vim) = editor(&rig, "", Some("t"), None);
    typed(&host, &mut tui, "iy");
    typed(&peer, &mut other, "ix<Esc>");
    typed(&host, &mut tui, "<Esc>");
    for (command, path) in [("w", "one"), ("w!", "two")] {
        typed(&host, &mut tui, &format!(":%{command} {path}<CR>"));
        assert_eq!(vim.message(), "written");
        let expected = b"y".iter().chain(&bytes).chain(b"\n");
        assert!(rig.disk(path).iter().eq(expected));
    }
    assert!(rig.disk("t").iter().eq(&bytes));
}

#[test]
fn copy_uses_the_same_end_of_line_rule_after_a_conflict() {
    let raw = [b"tee\n".as_slice(), &vec![255; 70_000]].concat();
    for bytes in [b"tee".as_slice(), b"tee\n", &raw] {
        let rig = Rig::new("copy-eol");
        rig.file("t", bytes);
        rig.file("fresh", bytes);
        let (fresh, mut current) = open(&rig, "fresh");
        typed(&fresh, &mut current, "iy<Esc>:w before<CR>");
        typed(&fresh, &mut current, ":%w lines<CR>");
        let (peer, mut other) = open(&rig, "t");
        let (host, mut tui, vim) = editor(&rig, "", Some("t"), None);
        typed(&host, &mut tui, "iy");
        typed(&peer, &mut other, "ix<Esc>");
        typed(&host, &mut tui, "<Esc>");
        assert!(vim.message().starts_with("W12:"), "{}", vim.message());
        typed(&host, &mut tui, ":w! after<CR>");
        typed(&host, &mut tui, ":%w! again<CR>");
        let ordinary = rig.disk("before");
        assert!(ordinary.iter().eq(b"y".iter().chain(with_eol(bytes))));
        assert!(rig.disk("after").iter().eq(&ordinary));
        assert!(rig.disk("lines").iter().eq(&rig.disk("again")));
    }
}

fn with_eol(bytes: &[u8]) -> impl Iterator<Item = &u8> {
    bytes.iter().chain((!bytes.ends_with(b"\n")).then_some(&b'\n'))
}

#[test]
fn copy_advice_checks_the_live_text_after_a_hex_edit() {
    for size in [4, 70_000] {
        let rig = Rig::new("copy-hex-advice");
        rig.load("hex", reovim_module_hex::boot("")).unwrap();
        let mut bytes = b"tee\n".to_vec();
        bytes.resize(size, b'a');
        rig.file("t", &bytes);
        let (peer, mut other) = open(&rig, "t");
        let (host, mut tui, vim) = editor(&rig, "", Some("t"), None);
        typed(&host, &mut tui, "iy");
        typed(&peer, &mut other, ":mount hex<CR>10lrF");
        typed(&host, &mut tui, "<Esc>");
        let advice = vim.message();
        assert!(
            advice.contains(":w NAME") && advice.contains(":e!"),
            "{advice}"
        );
        assert!(!advice.contains(":w!"));
        typed(&host, &mut tui, ":w!<CR>");
        assert!(vim.message().contains("UTF-8"), "{}", vim.message());
        typed(&host, &mut tui, ":w copy<CR>");
        assert!(
            rig.disk("copy").iter().eq(b"y".iter().chain(with_eol(&bytes)))
        );
        assert_eq!(rig.disk("t"), bytes);
    }
}

#[test]
fn copy_w12_tracks_a_later_hex_edit() {
    let rig = Rig::new("copy-advice-again");
    rig.load("hex", reovim_module_hex::boot("")).unwrap();
    rig.file("t", b"tee\n");
    let (peer, mut other) = open(&rig, "t");
    let (host, mut tui, vim) = editor(&rig, "", Some("t"), None);
    typed(&host, &mut tui, "iy");
    typed(&peer, &mut other, "ix<Esc>");
    typed(&host, &mut tui, "<Esc>");
    assert!(vim.message().contains(":w!"), "{}", vim.message());
    typed(&peer, &mut other, ":mount hex<CR>10lrF");
    typed(&host, &mut tui, "u");
    assert!(vim.message().contains(":w NAME"), "{}", vim.message());
}

#[test]
fn copy_idle_behind_without_lf_only_offers_reload() {
    for size in [3, (15 << 20) + 10] {
        let rig = Rig::new("copy-idle");
        let mut bytes = b"tee".to_vec();
        bytes.resize(size, b'a');
        rig.file("t", &bytes);
        let (peer, mut other) = open(&rig, "t");
        let (host, mut tui, vim) = editor(&rig, "", Some("t"), None);
        typed(&peer, &mut other, "ix<Esc>");
        for command in [":w<CR>", ":w!<CR>"] {
            typed(&host, &mut tui, command);
            assert_eq!(
                vim.message(),
                "W12: changed in another Client. :e! takes theirs"
            );
            assert!(vim.text().as_bytes().iter().eq(&bytes));
            assert!(!status(&mut tui).contains("[+]"));
            assert!(rig.disk("t").iter().eq(&bytes));
        }
        typed(&host, &mut tui, ":e!<CR>");
        assert!(vim.text().as_bytes().iter().eq(b"x".iter().chain(&bytes)));
    }
}

#[test]
fn copy_overwrite_undo_at_the_pending_limit() {
    for size in [(15 << 20) - 2, (15 << 20) - 1] {
        let rig = Rig::new("copy-undo-limit");
        let mut bytes = b"tee\n".to_vec();
        bytes.resize(size, b'a');
        rig.file("t", &bytes);
        let (peer, mut other) = open(&rig, "t");
        let (host, mut tui, vim) = editor(&rig, "", Some("t"), None);
        typed(&host, &mut tui, "iy");
        typed(&peer, &mut other, "ix<Esc>");
        typed(&host, &mut tui, "<Esc>:w!<CR>");
        assert_eq!(vim.message(), "written");
        assert!(rig.disk("t").iter().eq(b"y".iter().chain(with_eol(&bytes))));
        typed(&host, &mut tui, "u");
        assert!(vim.text().as_bytes().iter().eq(b"x".iter().chain(&bytes)));
    }
}

#[test]
fn named_copy_follows_links_only_with_bang() {
    linked_copy(false);
    linked_copy(true);
}

fn linked_copy(stale: bool) {
    use std::os::unix::fs::symlink;
    let rig = Rig::new(if stale { "links-stale" } else { "links-fresh" });
    rig.file("t", b"tee\n");
    rig.file("one", b"old target");
    rig.file("two", b"old target");
    symlink("one", rig.dir().join("sym")).unwrap();
    std::fs::hard_link(rig.dir().join("two"), rig.dir().join("hard")).unwrap();
    let (peer, mut other) = open(&rig, "t");
    let (host, mut tui, vim) = editor(&rig, "", Some("t"), None);
    typed(&host, &mut tui, "iy");
    if stale {
        typed(&peer, &mut other, "ix<Esc>");
    }
    typed(&host, &mut tui, "<Esc>");
    for (link, file) in [("sym", "one"), ("hard", "two")] {
        typed(&host, &mut tui, &format!(":w {link}<CR>"));
        assert_eq!(vim.message(), E13);
        assert_eq!(rig.disk(file), b"old target");
        typed(&host, &mut tui, &format!(":w! {link}<CR>"));
        assert_eq!(vim.message(), "written");
        assert_eq!(rig.disk(file), b"ytee\n");
        assert_eq!(rig.disk(link), rig.disk(file));
    }
    assert!(rig.dir().join("sym").is_symlink());
    assert_eq!(rig.disk("t"), b"tee\n");
    if stale {
        typed(&host, &mut tui, ":w<CR>");
        assert!(vim.message().starts_with("W12:"));
    }
}

#[test]
fn named_copy_preserves_a_dangling_link() {
    for stale in [false, true] {
        let rig = Rig::new("dangling-copy");
        rig.file("t", b"tee\n");
        let link = rig.dir().join("dang");
        std::os::unix::fs::symlink("missing", &link).unwrap();
        let (peer, mut other) = open(&rig, "t");
        let (host, mut tui, vim) = editor(&rig, "", Some("t"), None);
        typed(&host, &mut tui, "iy");
        if stale {
            typed(&peer, &mut other, "ix<Esc>");
        }
        typed(&host, &mut tui, "<Esc>:w dang<CR>");
        assert_eq!(vim.message(), E13);
        typed(&host, &mut tui, ":w! dang<CR>");
        assert_eq!(vim.message(), format!("{E212}: Gone"));
        assert!(link.is_symlink());
        assert!(!link.exists());
    }
}

#[test]
fn named_copy_loses_to_a_creator_before_seal() {
    use reovim_kernel_interface::Op;
    let rig = Rig::new("late-creator");
    rig.file("t", b"tee\n");
    let (host, mut tui, vim) = editor(&rig, "", Some("t"), None);
    let path = rig.dir().join("late");
    // Observers see completed requests. The job exists after begin_new,
    // but the Client cannot send bytes or seal until this reply returns.
    rig.observe(move |op| {
        use std::io::Write;
        if let Op::Call { api, .. } = op
            && *api == reovim_fs_api::creation::hash()
        {
            let mut other = std::fs::File::create_new(&path).unwrap();
            other.write_all(b"theirs").unwrap();
        }
    });
    typed(&host, &mut tui, ":w late<CR>");
    assert_eq!(rig.disk("late"), b"theirs");
    assert_eq!(vim.message(), E13);
}
