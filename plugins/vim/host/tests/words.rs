//! The `:` line over the tui and the rig: every name under
//! `/self/vim/bin` by its full spelling and by the beginning the
//! listing's order computes for it, and a line that is none of them,
//! which goes to the shell.
//!
//! The corpus judges the short forms it uses and nothing else, so
//! what the full names and the shell's lines do is judged here, by
//! what happened: the step the editor ended in, the status row, the
//! text, the file on disk, the search marks, and what a listing was
//! started over.

mod common;
use common::completed as typed;

use std::rc::Rc;

use reovim_client::Host;
use reovim_client::dev::{Clip, Table, Want};
use reovim_client_api::{MATCH, window};
use reovim_client_tui::{Step, Tui};
use reovim_rig::{Rig, Seen, Stub, listed, opened};
use reovim_sdk::sgr;
use reovim_sdk::{cell, decode, ops, walk::ROOT};

/// The one editor a test drives, over whichever Plugin the table gives.
type Editor = Tui;

/// The app's table in the small: Vim for a cell, the stub for a
/// Container.
///
/// One `Editor` across every swap, as the app's own table gives one
/// (01.0).
fn table(seen: &Seen) -> Table {
    let seen = seen.clone();
    let vim = reovim_plugin_vim_host::Editor::new();
    Box::new(move |want| match want {
        Want::Cell => Some((String::from("vim"), vim.booted())),
        Want::Container => Some((
            String::from("listing"),
            Stub::booted(&seen, "-- LISTING --"),
        )),
        Want::Named(_) => None,
    })
}

/// A rig whose root holds `d`, which holds `alpha`, `note`, `other`
/// and `sub`. The editor is over `note` and was started in `d`.
fn work(test: &str) -> Rig {
    let rig = Rig::new(test);
    std::fs::create_dir_all(rig.dir().join("d/sub")).unwrap();
    rig.file("d/alpha", b"");
    rig.file("d/note", b"one\ntwo\n");
    rig.file("d/other", b"three\n");
    rig
}

/// An editor over `d/note` and the Host it stands in, which is how
/// anything else at this Client reads the tree it registered in.
fn hosted(rig: &Rig, seen: &Seen) -> (Rc<Host>, Editor) {
    let host = rig.searching(None);
    let tui =
        opened(&host, table(seen), Clip::none(), "d", Some("d/note"), None)
            .unwrap();
    (host, tui)
}

/// An editor over `d/note`, started in `d`.
fn over(rig: &Rig, seen: &Seen) -> (Rc<Host>, Editor) {
    hosted(rig, seen)
}

/// What `text` did to an editor of its own, in one line: the step it
/// ended in, the status row, the text shown, what `note` holds on
/// disk, how many search marks are on the frame, and how many
/// listings were started.
fn done(name: &str, keys: &str) -> String {
    let rig = work(name);
    let seen = Seen::default();
    let (host, mut tui) = hosted(&rig, &seen);
    let step = typed(&host, &mut tui, keys);
    let frame = tui.frame(80, 24).unwrap();
    let disk = String::from_utf8(rig.disk("d/note")).unwrap();
    // The editor that quit never showed itself again, so its status
    // row still holds the command line as it was typed, which nobody
    // sees and which is not what the word did.
    let status = match step {
        Step::Quit(_) => String::from("quit"),
        _ => frame.status.clone(),
    };
    let shown = if matches!(step, Step::Quit(_)) {
        resource_lines(&host)
    } else {
        let rows = resource_lines(&host).len().max(1);
        frame.lines[..rows].to_vec()
    };
    let marks = frame
        .runs
        .iter()
        .flatten()
        .filter(|run| run.style == sgr::look(MATCH))
        .count();
    format!(
        "{step:?} [{status}] {:?} disk={disk:?} marks={marks} listed={}",
        shown,
        seen.borrow().len()
    )
}

/// Quit does not paint another frame; compare the completed Buffer instead.
fn resource_lines(host: &Host) -> Vec<String> {
    let ctx = host.own();
    let current =
        cell::resolve(&ctx, ROOT, "/self/dev/windows/0/current").unwrap();
    let view: window::View =
        decode(&ops::bytes(&ctx, current).unwrap()).unwrap();
    let text = String::from_utf8(ops::bytes(&ctx, view.over).unwrap()).unwrap();
    text.lines().map(String::from).collect()
}

/// One name of Vim's: a line that uses it in full, the same line by
/// its abbreviation, and what both do.
struct Case {
    full: &'static str,
    short: &'static str,
    done: &'static str,
}

#[test]
fn every_name_runs_by_its_full_spelling_and_by_its_abbreviation() {
    let cases = [
        Case {
            full: "ix<Esc>:write<CR>",
            short: "ix<Esc>:w<CR>",
            done: "Changed [note  1:1  r2   written] [\"xone\", \"two\"] \
                   disk=\"xone\\ntwo\\n\" marks=0 listed=0",
        },
        Case {
            full: "ix<Esc>:wq<CR>",
            short: "ix<Esc>:wq<CR>",
            done: "Quit(0) [quit] [\"xone\", \"two\"] \
                   disk=\"xone\\ntwo\\n\" marks=0 listed=0",
        },
        Case {
            full: ":quit<CR>",
            short: ":q<CR>",
            done: "Quit(0) [quit] [\"one\", \"two\"] \
                   disk=\"one\\ntwo\\n\" marks=0 listed=0",
        },
        Case {
            full: "ix<Esc>:xit<CR>",
            short: "ix<Esc>:x<CR>",
            done: "Quit(0) [quit] [\"xone\", \"two\"] \
                   disk=\"xone\\ntwo\\n\" marks=0 listed=0",
        },
        Case {
            full: ":cquit<CR>",
            short: ":cq<CR>",
            done: "Quit(1) [quit] [\"one\", \"two\"] \
                   disk=\"one\\ntwo\\n\" marks=0 listed=0",
        },
        Case {
            full: ":substitute/one/ONE/<CR>",
            short: ":s/one/ONE/<CR>",
            done: "Changed [note  1:1  r2[+]   ] [\"ONE\", \"two\"] \
                   disk=\"one\\ntwo\\n\" marks=0 listed=0",
        },
        Case {
            full: ":set nothere<CR>",
            short: ":se nothere<CR>",
            done: "Changed [note  1:1  r1   E518: Unknown option: nothere] \
                   [\"one\", \"two\"] disk=\"one\\ntwo\\n\" marks=0 listed=0",
        },
        Case {
            full: ":set hls<CR>/one<CR>:nohlsearch<CR>",
            short: ":set hls<CR>/one<CR>:noh<CR>",
            done: "Changed [note  1:1  r1   ] [\"one\", \"two\"] \
                   disk=\"one\\ntwo\\n\" marks=0 listed=0",
        },
        Case {
            full: ":edit other<CR>",
            short: ":e other<CR>",
            done: "Changed [other  1:1  r1   ] [\"three\"] \
                   disk=\"one\\ntwo\\n\" marks=0 listed=0",
        },
        Case {
            full: ":explore<CR>",
            short: ":ex<CR>",
            done: "Changed [d  1:1  r1   -- LISTING --] [\"\"] \
                   disk=\"one\\ntwo\\n\" marks=0 listed=1",
        },
    ];
    for (at, case) in cases.iter().enumerate() {
        let full = done(&format!("words-full-{at}"), case.full);
        let short = done(&format!("words-short-{at}"), case.short);
        assert_eq!(full, case.done, "{}", case.full);
        assert_eq!(short, case.done, "{}", case.short);
    }

    // The marks the search left are what `:nohlsearch` took away.
    let marked = done("words-marked", ":set hls<CR>/one<CR>");
    assert!(marked.contains("marks=1"), "{marked}");
}

#[test]
fn the_listing_is_every_full_name_and_every_abbreviation() {
    let rig = work("words-order");
    let seen = Seen::default();
    let (host, _tui) = hosted(&rig, &seen);
    let names = listed(&host, "/self/vim/bin");
    let full = [
        "write",
        "wq",
        "quit",
        "xit",
        "cquit",
        "substitute",
        "set",
        "nohlsearch",
        "edit",
        "explore",
        "cli",
        "global",
        "vglobal",
        "delete",
        "buffer",
        "buffers",
        "bnext",
        "bprevious",
        "bdelete",
        "qall",
        "wall",
        "wqall",
        "FipeRun",
        "FipeRunNext",
        "FipeRunAll",
        "FipeRestart",
        "FipeRepl",
        "DiagnosticNext",
        "DiagnosticPrevious",
        "GitNextHunk",
        "GitPreviousHunk",
        "GitStageHunk",
        "GitResetHunk",
        "GitPreviewHunk",
        "GitBlameLine",
        "GitBranches",
        "GitLog",
        "bind",
        "point",
        "goto",
        "search",
        "pick",
        "sg",
    ];
    // Full names, in `declared`'s own order, and their
    // abbreviations beside them: nvim's own minimum for a name it
    // has (`nohlsearch` needs `noh`, not the `n` a fixed 26-name set
    // would leave unique), and `explore`/`cli`'s own, reovim's own
    // names, which nvim names no minimum for at all.
    let mut at = 0;
    for name in full {
        at += names[at..].iter().position(|n| n == name).unwrap() + 1;
    }
    for (short, canonical) in [
        ("w", "write"),
        ("wq", "wq"),
        ("q", "quit"),
        ("x", "xit"),
        ("cq", "cquit"),
        ("s", "substitute"),
        ("se", "set"),
        ("noh", "nohlsearch"),
        ("e", "edit"),
        ("ex", "explore"),
        ("clo", "close"),
        ("g", "global"),
        ("v", "vglobal"),
        ("d", "delete"),
        ("b", "buffer"),
        ("bn", "bnext"),
        ("bp", "bprevious"),
        ("bd", "bdelete"),
        ("qa", "qall"),
        ("wa", "wall"),
        ("wqa", "wqall"),
    ] {
        assert!(names.iter().any(|n| n == short), "{short} is not listed");
        assert_eq!(
            reovim_plugin_vim::bins::canonical(short),
            canonical,
            "{short}"
        );
    }
    // `nohlsearch` needs `noh`: a fixed 26-name set would leave `n`
    // unique too, but nvim does not take it, and neither does this.
    assert!(!names.iter().any(|n| n == "n"), "n is not nohlsearch's");
    // `c` is nvim's `:change` and reovim has none: `cquit` begins at
    // `cq`, as `:help :cq` spells it, and `c` names nothing at all.
    assert!(!names.iter().any(|n| n == "c"), "c is nvim's :change");
    // `buffers` takes no shorter form at all: `b`..`buffe` are
    // `buffer`'s own, `buf` among them.
    assert_eq!(reovim_plugin_vim::bins::canonical("buf"), "buffer");
    // `bind`, `point`, `goto` and `search` are reovim's own, none of
    // nvim's, and take no shorter form at all — a fixed 26-name set
    // would leave `bi`, `p`, `go` and `sea` unique, but nothing here
    // answers them.
    for short in ["bi", "p", "go", "sea"] {
        assert!(!names.iter().any(|n| n == short), "{short} names nothing");
    }

    // A prefix of a shell name still is not its full spelling.
    assert!(!names.iter().any(|name| name.starts_with("wat")));
    assert!(!names.iter().any(|name| name.starts_with('l')));
}

#[test]
fn a_line_of_the_shells_runs_where_the_buffer_is() {
    let rig = work("words-cli");
    let seen = Seen::default();
    let (host, mut tui) = over(&rig, &seen);
    let said = |tui: &mut Editor| {
        let status = tui.frame(80, 24).unwrap().status;
        status.split_once("r1   ").map(|(_, said)| said.to_string()).unwrap()
    };

    // The listing opens below the file. A single path stays on the row.
    assert_eq!(typed(&host, &mut tui, ":ls<CR>"), Step::Changed);
    let shown = tui.frame(80, 24).unwrap().lines;
    assert!(
        shown.windows(4).any(|rows| rows
            .iter()
            .map(|r| r.trim_end())
            .eq(["alpha", "note", "other", "sub"])),
        "{shown:?}"
    );
    typed(&host, &mut tui, "q");
    assert_eq!(typed(&host, &mut tui, ":pwd<CR>"), Step::Changed);
    assert_eq!(said(&mut tui), "/module/fs/root/d");

    // `:cd` moves that line and nothing else.
    assert_eq!(typed(&host, &mut tui, ":cd sub<CR>"), Step::Changed);
    assert_eq!(said(&mut tui), "");
    assert_eq!(typed(&host, &mut tui, ":pwd<CR>"), Step::Changed);
    assert_eq!(said(&mut tui), "/module/fs/root/d/sub");
    assert_eq!(typed(&host, &mut tui, ":cd \"-\"<CR>:pwd<CR>"), Step::Changed);
    assert_eq!(said(&mut tui), "/module/fs/root/d");

    // A line that did not run says why as the shell says it, and a
    // first token under no directory of PATH is E492, as it always
    // was.
    assert_eq!(typed(&host, &mut tui, ":ls /nothere<CR>"), Step::Changed);
    assert!(said(&mut tui).contains("coreutils.ls: /nothere is missing"));
    assert_eq!(typed(&host, &mut tui, ":zz<CR>"), Step::Changed);
    assert_eq!(said(&mut tui), "E492: Not an editor command: zz");

    // The text is the Buffer's throughout: a line of the shell's reads
    // the tree, it does not write the file.
    assert_eq!(tui.frame(80, 24).unwrap().lines[..2], ["one", "two"]);
    assert_eq!(rig.disk("d/note"), b"one\ntwo\n");
}

#[test]
fn a_following_line_is_read_once_and_its_cell_closed() {
    let rig = work("words-follow");
    let seen = Seen::default();
    let (host, mut tui) = over(&rig, &seen);
    // The output Buffer holds what the cell yielded at the one
    // read, a Plugin having no tick to read it again, and the cell is
    // closed after it, which ends the follow.
    assert_eq!(typed(&host, &mut tui, ":follow note<CR>"), Step::Changed);
    let draft = tui.over().unwrap();
    assert_eq!(ops::bytes(&host.own(), draft).unwrap(), b"one\ntwo\n");
    typed(&host, &mut tui, "q");
    rig.file("d/stream.fipe", b"follow note\n");
    typed(&host, &mut tui, ":source stream.fipe<CR>");
    assert_eq!(
        ops::bytes(&host.own(), tui.over().unwrap()).unwrap(),
        b"one\ntwo\n"
    );
    let mut other = rig.client();
    let cat = other.resolve("/bin/cat").unwrap();
    assert_eq!(other.children(cat), Ok(Vec::new()), "no cell was left");
}

#[test]
fn a_missing_file_opens_a_named_draft_without_creating_it() {
    let rig = work("words-e345");
    let seen = Seen::default();
    let (host, mut tui) = over(&rig, &seen);
    assert_eq!(typed(&host, &mut tui, ":edit nothere<CR>"), Step::Changed);
    let frame = tui.frame(80, 24).unwrap();
    assert!(frame.status.starts_with("nothere  "));
    assert_eq!(frame.lines[..1], [""]);
    assert!(!rig.dir().join("d/nothere").exists());
    typed(&host, &mut tui, "ix<Esc>:w<CR>");
    assert_eq!(rig.disk("d/nothere"), b"x\n");
}

#[test]
fn a_line_that_is_only_a_range_is_that_line() {
    let rig = work("words-range");
    let seen = Seen::default();
    let (host, mut tui) = over(&rig, &seen);
    let at = |tui: &mut Editor| {
        let status = tui.frame(80, 24).unwrap().status;
        status.split_whitespace().nth(1).unwrap().to_string()
    };
    assert_eq!(typed(&host, &mut tui, ":2<CR>"), Step::Changed);
    assert_eq!(at(&mut tui), "2:1");
    assert_eq!(typed(&host, &mut tui, ":1<CR>"), Step::Changed);
    assert_eq!(at(&mut tui), "1:1");
    assert_eq!(typed(&host, &mut tui, ":$<CR>"), Step::Changed);
    assert_eq!(at(&mut tui), "2:1");
    // A line with nothing on it at all is nothing.
    assert_eq!(typed(&host, &mut tui, ":<CR>"), Step::Changed);
    assert_eq!(at(&mut tui), "2:1");
}

#[test]
fn big_folds_punctuation_into_the_word() {
    for (keys, column) in [("W", 4), ("$B", 4), ("E", 2)] {
        let mut vim = common::on("a.b c-d\n");
        common::typed(&mut vim, keys);
        assert_eq!(vim.position(), (0, column), "{keys}");
    }
}

#[test]
fn ge_lands_on_the_end_before() {
    for (text, keys, position) in [
        ("ab cd\n", "wge", (0, 1)),
        ("ab\n\ncd\n", "Gge", (1, 0)),
        ("ab cd\n", "lge", (0, 0)),
        ("a.b c-d\n", "$gE", (0, 2)),
    ] {
        let mut vim = common::on(text);
        common::typed(&mut vim, keys);
        assert_eq!(vim.position(), position, "{keys}");
    }
}
