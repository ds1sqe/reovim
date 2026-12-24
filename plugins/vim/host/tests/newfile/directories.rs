use super::{E212, Rig, Step, editor, frame, open, status, typed};
use reovim_rig::said;
use reovim_sdk::{cell, ops, walk::ROOT};
use std::fs;
use std::os::unix::fs::PermissionsExt as _;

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
    assert_eq!(
        said(&mut tui),
        format!("{E212}: Cannot make directory note/: a file is in its place")
    );
    assert_eq!(rig.disk("note"), b"first\n", "the file is untouched");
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
    let mode = |bits| fs::Permissions::from_mode(bits);
    fs::set_permissions(rig.dir(), mode(0o555)).unwrap();
    for keys in ["ZZ", ":w<CR>"] {
        typed(&host, &mut tui, keys);
        assert_eq!(
            said(&mut tui),
            format!("{E212}: Cannot make directory sub/: permission denied")
        );
        assert_eq!(frame(&mut tui).lines[0], "Xold");
        assert!(status(&mut tui).contains("[+]"));
    }
    fs::set_permissions(rig.dir(), mode(0o755)).unwrap();
    assert_eq!(typed(&host, &mut tui, "ZZ"), Step::Quit(0));
    assert_eq!(rig.disk("sub/note"), b"Xold\n");
}

#[test]
fn named_writes_report_only_the_first_directory_they_make() {
    let rig = Rig::new("named-directories");
    fs::create_dir(rig.dir().join("work")).unwrap();
    rig.file("work/source", b"word\n");
    let (host, mut tui, _) = editor(&rig, "work", Some("work/source"), None);
    for (command, path, message) in [
        (":w", "a/b/c", "written; made directory a/"),
        (":w!", "a/m/n", "written; made directory a/m/"),
        (":%w", "a/b/new/file", "written; made directory a/b/new/"),
        (":w", "a/b/d", "written"),
        (":w", "../outside/e", "written; made directory /outside/"),
    ] {
        typed(&host, &mut tui, &format!("{command} {path}<CR>"));
        assert_eq!(said(&mut tui), message, "{command} {path}");
        assert_eq!(rig.disk(&format!("work/{path}")), b"word\n");
        let ctx = host.own();
        let rd = cell::resolve(&ctx, ROOT, "/self/vim/messages").unwrap();
        let messages = reovim_client_region::messages::parse(
            &ops::bytes(&ctx, rd).unwrap(),
        )
        .unwrap();
        assert_eq!(messages.last().unwrap().text, message);
    }
}

#[test]
fn saving_remakes_removed_directories_once() {
    for keys in [":w<CR>", ":wa<CR>", "ZZ", ":x<CR>", ":%w!<CR>"] {
        let rig = Rig::new("removed-directories");
        let dir = rig.dir().join("sub");
        fs::create_dir_all(dir.join("deep")).unwrap();
        rig.file("sub/deep/note", b"old\n");
        let (host, mut tui, vim) =
            editor(&rig, "", Some("sub/deep/note"), None);
        typed(&host, &mut tui, "iX<Esc>");
        fs::remove_dir_all(dir).unwrap();
        let step = typed(&host, &mut tui, keys);
        assert_eq!(vim.message(), "written; made directory sub/", "{keys}");
        assert_eq!(rig.disk("sub/deep/note"), b"Xold\n");
        if matches!(keys, "ZZ" | ":x<CR>") {
            assert_eq!(step, Step::Quit(0));
        } else {
            typed(&host, &mut tui, ":w<CR>");
            assert_eq!(vim.message(), "written");
        }
    }
}

#[test]
fn write_all_restores_a_hidden_buffers_parent() {
    let rig = Rig::new("hidden-parent");
    rig.file("current", b"current\n");
    fs::create_dir(rig.dir().join("sub")).unwrap();
    rig.file("sub/other", b"old\n");
    let (host, mut tui) = open(&rig, "current");
    let ctx = host.own();
    let rd = cell::resolve(&ctx, ROOT, "/module/fs/root/sub/other").unwrap();
    let draft = reovim_client_region::drafted(&ctx, Some(rd)).unwrap();
    ops::put(&ctx, draft, b"updated\n".to_vec()).unwrap();
    fs::remove_dir_all(rig.dir().join("sub")).unwrap();
    typed(&host, &mut tui, ":wa<CR>");
    assert_eq!(said(&mut tui), "written; made directory sub/");
    assert_eq!(rig.disk("sub/other"), b"updated\n");
    assert_eq!(rig.disk("current"), b"current\n");
}

#[test]
fn a_failed_name_can_be_written_after_the_file_in_its_way_moves() {
    let rig = Rig::new("moved-obstacle");
    rig.file("source", b"text\n");
    rig.file("sub", b"obstacle\n");
    let (host, mut tui) = open(&rig, "source");
    typed(&host, &mut tui, ":w sub/note<CR>");
    assert_eq!(
        said(&mut tui),
        format!("{E212}: Cannot make directory sub/: a file is in its place")
    );
    assert_eq!(rig.disk("sub"), b"obstacle\n");
    fs::remove_file(rig.dir().join("sub")).unwrap();
    typed(&host, &mut tui, ":w sub/note<CR>");
    assert_eq!(said(&mut tui), "written; made directory sub/");
    assert_eq!(rig.disk("sub/note"), b"text\n");
}

fn enable_listing(
    host: &reovim_client::Host,
    vim: &reovim_plugin_vim_host::Editor,
) {
    let provider = reovim_plugin_explorer::provider();
    host.load("directories", provider.module, provider.drivers).unwrap();
    let service =
        cell::resolve(&host.own(), ROOT, "/self/directories/list").unwrap();
    vim.directory_provider(service, None);
}

#[test]
fn write_all_from_the_listing_writes_a_new_file_in_the_other_window() {
    let rig = Rig::new("new-listing");
    fs::create_dir(rig.dir().join("work")).unwrap();
    let (host, mut tui, vim) =
        editor(&rig, "work", Some("work/foo/bar/baz.txt"), None);
    enable_listing(&host, &vim);
    typed(&host, &mut tui, "ifirst<Esc>:e .<CR>");
    assert!(status(&mut tui).contains("[readonly]"), "{}", status(&mut tui));
    typed(&host, &mut tui, ":wa<CR>");
    assert_eq!(vim.message(), "written; made directory foo/");
    assert_eq!(rig.disk("work/foo/bar/baz.txt"), b"first\n");
    typed(&host, &mut tui, ":q<CR>A again<Esc>:w<CR>");
    assert_eq!(vim.message(), "written");
    assert_eq!(rig.disk("work/foo/bar/baz.txt"), b"first again\n");
}

#[test]
fn write_all_saves_the_new_file_and_the_existing_file() {
    let rig = Rig::new("new-and-existing");
    fs::create_dir(rig.dir().join("work")).unwrap();
    let (host, mut tui, vim) =
        editor(&rig, "work", Some("work/foo/bar/baz.txt"), None);
    rig.file("work/other", b"old\n");
    typed(&host, &mut tui, "ifirst<Esc>:split other<CR>iX<Esc>:wa<CR>");
    assert_eq!(rig.disk("work/other"), b"Xold\n");
    assert_eq!(rig.disk("work/foo/bar/baz.txt"), b"first\n");
    assert_eq!(vim.message(), "written; made directory foo/");
    assert_eq!(typed(&host, &mut tui, ":qa<CR>"), Step::Quit(0));
}

fn hidden_file(
    rig: &Rig,
) -> (
    std::rc::Rc<reovim_client::Host>,
    reovim_client_tui::Tui,
    std::rc::Rc<reovim_plugin_vim_host::Editor>,
) {
    rig.file("other", b"old\n");
    let (host, mut tui, vim) = editor(rig, "", Some("foo/bar/baz.txt"), None);
    typed(&host, &mut tui, "ifirst<Esc>:split other<CR><C-w>j:hide<CR>");
    assert_eq!(vim.text(), "old\n");
    (host, tui, vim)
}

#[test]
fn buffers_shows_a_hidden_modified_new_file() {
    let rig = Rig::new("hidden-buffers");
    let (host, mut tui, vim) = hidden_file(&rig);
    typed(&host, &mut tui, ":buffers<CR>");
    assert!(vim.text().lines().any(|l| l.ends_with("+ foo/bar/baz.txt")));
}

#[test]
fn quit_all_names_a_hidden_modified_new_file() {
    let rig = Rig::new("hidden-quit");
    let (host, mut tui, vim) = hidden_file(&rig);
    assert_ne!(typed(&host, &mut tui, ":qa<CR>"), Step::Quit(0));
    assert_eq!(
        vim.message(),
        "E162: No write since last change for buffer \"foo/bar/baz.txt\""
    );
    assert!(!rig.dir().join("foo").exists());
}

#[test]
fn write_all_includes_the_hidden_new_file_before_quitting() {
    for command in [":wa<CR>", ":wqa<CR>", ":xa<CR>"] {
        let rig = Rig::new("hidden-new-write");
        let (host, mut tui, vim) = hidden_file(&rig);
        let step = typed(&host, &mut tui, command);
        if command == ":wa<CR>" {
            assert_eq!(vim.message(), "written; made directory foo/");
            assert_eq!(vim.text(), "old\n");
            assert_eq!(typed(&host, &mut tui, ":qa<CR>"), Step::Quit(0));
        } else {
            assert_eq!(step, Step::Quit(0), "{command}");
        }
        assert_eq!(rig.disk("foo/bar/baz.txt"), b"first\n");
    }
}

#[test]
fn a_written_copy_names_an_earlier_partial_that_cannot_be_removed() {
    let rig = Rig::new("earlier-partial");
    rig.file("source", b"before\n");
    let dir = rig.dir().join("out");
    let moved = rig.dir().join("previous");
    fs::create_dir(&dir).unwrap();
    let copy = dir.join("copy");
    let (wake, mut ready) = reovim_host::wake::pair().unwrap();
    let mut old =
        reovim_host::fs::start_new(copy.to_str().unwrap(), 6, Some(wake))
            .unwrap();
    assert!(old.write(0, b"bad").unwrap());
    assert!(ready.wait(reovim_rig::DISK_WAIT_MS).unwrap());
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
    drop(old);
    assert!(ready.wait(reovim_rig::DISK_WAIT_MS).unwrap());
    fs::rename(&dir, &moved).unwrap();
    let partial = moved.read_dir().unwrap().next().unwrap().unwrap().path();
    let name = partial.file_name().unwrap().display();
    let warning = format!(" (could not remove an earlier partial copy {name})");
    let (host, mut tui, vim) = editor(&rig, "", Some("source"), None);
    typed(&host, &mut tui, ":w out/copy<CR>");
    let expected = format!("written; made directory out/{warning}");
    assert_eq!(vim.message(), expected);
    let state = reovim_rig::save_state(&host).unwrap();
    assert_eq!(state.phase, "done");
    assert_eq!(state.error, "");
    assert_eq!(state.directory, "out/");
    let ctx = host.own();
    let rd = cell::resolve(&ctx, ROOT, "/self/vim/messages").unwrap();
    let messages =
        reovim_client_region::messages::parse(&ops::bytes(&ctx, rd).unwrap())
            .unwrap();
    assert_eq!(messages.last().unwrap().text, expected);
    assert_eq!(rig.disk("out/copy"), b"before\n");
    assert_eq!(fs::read(&partial).unwrap(), b"bad");

    typed(&host, &mut tui, ":e out/copy<CR>");
    typed(&host, &mut tui, "A fresh<Esc>:w<CR>");
    assert_eq!(vim.message(), format!("written{warning}"));
    assert_eq!(rig.disk("out/copy"), b"before fresh\n");
    assert!(!status(&mut tui).contains("[+]"));
    fs::set_permissions(&moved, fs::Permissions::from_mode(0o755)).unwrap();
    typed(&host, &mut tui, ":w<CR>");
    assert_eq!(vim.message(), "written");
    assert!(!partial.try_exists().unwrap());
    assert_eq!(rig.disk("source"), b"before\n");
}

#[test]
fn a_directory_that_was_a_file_meanwhile_opens_its_files() {
    let rig = Rig::new("kinds-directory");
    let sub = rig.dir().join("sub");
    rig.file("a", b"first\n");
    fs::create_dir(&sub).unwrap();
    let (host, mut tui) = open(&rig, "a");
    typed(&host, &mut tui, ":e sub<CR>:e a<CR>");
    fs::remove_dir(&sub).unwrap();
    rig.file("sub", b"a file\n");
    typed(&host, &mut tui, ":e sub<CR>");
    typed(&host, &mut tui, ":e sub<CR>");
    assert_eq!(frame(&mut tui).lines[0], "a file");
    typed(&host, &mut tui, ":w sub<CR>:e a<CR>");
    fs::remove_file(&sub).unwrap();
    fs::create_dir(&sub).unwrap();
    rig.file("sub/z", b"zed\n");
    typed(&host, &mut tui, ":e sub/z<CR>");
    assert_eq!(frame(&mut tui).lines[0], "zed", "{}", said(&mut tui));
}

/// The Buffer stays over its file while a directory is in its place.
#[test]
fn a_file_that_was_a_directory_meanwhile_is_written_again() {
    let rig = Rig::new("kinds-file");
    let path = rig.dir().join("a");
    rig.file("a", b"first\n");
    rig.file("other", b"other\n");
    let (host, mut tui) = open(&rig, "a");
    typed(&host, &mut tui, "iX<Esc>");
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    rig.file("a/y", b"why\n");
    typed(&host, &mut tui, ":w! a/y<CR>");
    assert_eq!(rig.disk("a/y"), b"Xfirst\n", "{}", said(&mut tui));
    typed(&host, &mut tui, ":w!<CR>");
    assert_eq!(said(&mut tui), "E502: \"a\" is a directory");
    fs::remove_dir_all(&path).unwrap();
    typed(&host, &mut tui, ":w!<CR>");
    assert_eq!(rig.disk("a"), b"Xfirst\n", "{}", said(&mut tui));
    typed(&host, &mut tui, ":e other<CR>:e a<CR>");
    assert_eq!(frame(&mut tui).lines[0], "Xfirst");
}
