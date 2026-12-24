//! Names that are a pipe, a socket, a device or a link to itself, and no
//! file.

mod common;

use common::one;
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, opened, said, typed};
use std::{os::unix, path::Path};

const KINDS: [&str; 4] = ["pipe", "socket", "device", "loop"];

fn put(kind: &str, path: &Path) {
    let _ = std::fs::remove_file(path);
    match kind {
        "pipe" => {
            let made = std::process::Command::new("mkfifo").arg(path).status();
            assert!(made.unwrap().success());
        }
        // The name stays when the listener goes.
        "socket" => drop(unix::net::UnixListener::bind(path).unwrap()),
        "loop" => unix::fs::symlink("u.txt", path).unwrap(),
        _ => unix::fs::symlink("/dev/full", path).unwrap(),
    }
}

/// `before` with `u.txt` a file, `keys` with it no file. What the row says
/// then, and the text.
fn row(kind: &str, before: &str, keys: &str) -> (String, String) {
    // The path of a socket has to be short.
    let test = std::thread::current();
    let rig = Rig::new(&format!("{kind}-{}", &test.name().unwrap()[..4]));
    rig.load("hex", reovim_module_hex::boot("")).unwrap();
    rig.file("a", b"abc\n");
    let path = rig.dir().join("u.txt");
    if before.is_empty() {
        put(kind, &path);
    } else {
        rig.file("u.txt", b"one\n");
    }
    let host = rig.utilities();
    let editor = Editor::new();
    let table = one(editor.clone());
    let mut tui =
        opened(&host, table, rig.clipping(), "", Some("a"), None).unwrap();
    tui.frame(120, 24).unwrap();
    typed(&mut tui, before);
    if !before.is_empty() {
        put(kind, &path);
    }
    typed(&mut tui, keys);
    reovim_rig::finish_write(&host, &mut tui);
    assert!(!path.is_file(), "{keys}");
    (said(&mut tui), editor.text())
}

const E503: &str = "E503: \"u.txt\" is not a file or writable device";
const OPEN: &str = ":e u.txt<CR>iX<Esc>";
const HELD: &str = ":e u.txt<CR>:e a<CR>";
const CLOSED: &str = ":e u.txt<CR>:e a<CR>:bd u.txt<CR>";

/// The changes stay, and the row says what is in the place of the file.
#[test]
fn a_write_says_that_the_name_is_no_file() {
    let own = [":w<CR>", ":w!<CR>", "ZZ", ":wa<CR>", ":1w!<CR>", ":e!<CR>"];
    let own = own.map(|keys| (OPEN, keys, "Xone\n"));
    let named = [
        (HELD, ":w u.txt<CR>"),
        (CLOSED, ":w! u.txt<CR>"),
        (CLOSED, ":1w! u.txt<CR>"),
        ("", ":w u.txt<CR>"),
        ("", ":w! u.txt<CR>"),
        ("", ":1w u.txt<CR>"),
    ];
    let named = named.map(|(before, keys)| (before, keys, "abc\n"));
    for kind in KINDS {
        for (before, keys, text) in own.into_iter().chain(named) {
            let found = row(kind, before, keys);
            assert_eq!(found, (E503.into(), text.into()), "{kind} {keys}");
        }
    }
}

/// The text of the file that was there still opens.
#[test]
fn an_open_says_that_the_name_is_no_file() {
    for kind in KINDS {
        for keys in [":e u.txt<CR>", ":split u.txt<CR>"] {
            let found = row(kind, "", keys);
            assert_eq!(found, (E503.into(), "abc\n".into()), "{kind} {keys}");
            let texts = [HELD, CLOSED].map(|before| row(kind, before, keys).1);
            assert_eq!(texts, ["one\n"; 2], "{kind} {keys}");
        }
        let (said, _) = row(kind, OPEN, ":checktime<CR>");
        let now = "\"u.txt\" is not a file or writable device now";
        assert_eq!(said, now, "{kind}");
        let (said, _) = row(kind, "", ":w u.txt/x<CR>");
        assert!(said.ends_with("u.txt/: a file is in its place"), "{said}");
    }
}
