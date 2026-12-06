//! The names of the `:` line as Drivers under `/self/vim/bin`,
//! over the tui and the rig.
//!
//! What the corpus pins is what a person types; what is pinned here is
//! the road it takes: the rest of the line as one argument, the range
//! and the bang as the environment the host set, the run's output as
//! what the status row says, and the same name run from outside every
//! frame of Vim's, where nothing of Vim's is on the stack; the run
//! from inside one is tests/cells.rs's, beside the read it re-enters.

mod common;
use common::completed as typed;

use std::fmt::Write as _;
use std::rc::Rc;

use common::cat;
use reovim_client::Host;
use reovim_client::dev::{Clip, Table, Want};
use reovim_client_tui::{Step, Tui};
use reovim_rig::{Rig, lines, opened, said};

/// Vim for a cell; nothing else is opened here. One `Editor` across
/// every swap, as the app's own table gives one (01.0).
fn table() -> Table {
    let vim = reovim_plugin_vim_host::Editor::new();
    Box::new(move |want| match want {
        Want::Cell => Some((String::from("vim"), vim.booted())),
        _ => None,
    })
}

/// An editor over `d/note`, started in `d`, and the Host it stands in.
fn over(test: &str) -> (Rig, Tui, Rc<Host>) {
    let rig = Rig::new(test);
    std::fs::create_dir_all(rig.dir().join("d")).unwrap();
    rig.file("d/note", b"one a\ntwo a\nthree a\n");
    let host = rig.utilities();
    let tui = opened(&host, table(), Clip::none(), "d", Some("d/note"), None)
        .unwrap();
    (rig, tui, host)
}

/// An editor over 12 lines of `d/note`, `a 1` through `a 12`, so a
/// range past a single digit has lines of its own to name.
fn twelve(name: &str) -> (Rig, Tui, Rc<Host>) {
    let rig = Rig::new(name);
    std::fs::create_dir_all(rig.dir().join("d")).unwrap();
    let mut lines = String::new();
    for n in 1..=12 {
        writeln!(lines, "a {n}").unwrap();
    }
    rig.file("d/note", lines.as_bytes());
    let host = rig.utilities();
    let tui = opened(&host, table(), Clip::none(), "d", Some("d/note"), None)
        .unwrap();
    (rig, tui, host)
}

#[test]
fn the_rest_of_the_line_is_one_argument_and_may_hold_a_space() {
    let (rig, mut tui, host) = over("ex-one-argument");

    // A name with a space in it is one name: the shell splits a line
    // it was given whole, and this line was not.
    assert_eq!(typed(&host, &mut tui, ":w my file<CR>"), Step::Changed);
    assert_eq!(said(&mut tui), "written");
    assert_eq!(rig.disk("d/my file"), b"one a\ntwo a\nthree a\n");

    // A spec with a space in it reaches Vim's own parser whole, which
    // is what the corpus's `subst-caret` and `subst-dot-star` need.
    assert_eq!(typed(&host, &mut tui, ":%s/^/> /<CR>"), Step::Changed);
    assert_eq!(lines(&mut tui)[..3], ["> one a", "> two a", "> three a"]);
    assert_eq!(typed(&host, &mut tui, ":%s/a$/= 1/<CR>"), Step::Changed);
    assert_eq!(lines(&mut tui)[..3], ["> one = 1", "> two = 1", "> three = 1"]);
}

#[test]
fn the_address_and_the_bang_reach_a_run_as_flags() {
    let (_rig, mut tui, host) = over("ex-address-flags");

    // The address is `substitute`'s own `address` field, filled from
    // the `--address` flag `ex` put on the line and resolved once.
    assert_eq!(typed(&host, &mut tui, ":2,3s/a/x/<CR>"), Step::Changed);
    assert_eq!(lines(&mut tui)[..3], ["one a", "two x", "three x"]);
    assert_eq!(typed(&host, &mut tui, "ggVj:s/o/0/<CR>"), Step::Changed);
    assert_eq!(lines(&mut tui)[..3], ["0ne a", "tw0 x", "three x"]);

    // Both are flags now, read off the line and not an environment a
    // token never fills: `write` takes `-b`, `--address ADDRESS`
    // (the lines a ranged `:w` writes) and a path, `substitute`
    // `--address ADDRESS` and its spec.
    assert_eq!(typed(&host, &mut tui, ":help \"write\"<CR>"), Step::Changed);
    assert_eq!(
        said(&mut tui),
        concat!(
            "write [path]                    ",
            "Write the current draft or the selected range."
        )
    );
    assert_eq!(
        typed(&host, &mut tui, ":help \"substitute\"<CR>"),
        Step::Changed
    );
    assert_eq!(
        said(&mut tui),
        concat!(
            "substitute [spec]               ",
            "Replace matches in the current line or selected range."
        )
    );

    // The bang is `bang`, which neither of these lines holds a token
    // for: `:q` over a draft is refused and `:q!` is not.
    assert_eq!(typed(&host, &mut tui, ":q<CR>"), Step::Changed);
    let e37 = "E37: No write since last change (add ! to override)";
    assert_eq!(said(&mut tui), e37);
    assert_eq!(typed(&host, &mut tui, ":q!<CR>"), Step::Quit(0));
}

#[test]
fn what_vim_would_have_said_is_what_the_run_printed() {
    let (_rig, mut tui, host) = over("ex-said");

    // A name prints; it does not fault. Every sentence a person saw
    // arrives as the first line of the run's output cell.
    assert_eq!(typed(&host, &mut tui, "ix<Esc>:q<CR>"), Step::Changed);
    assert_eq!(
        said(&mut tui),
        "E37: No write since last change (add ! to override)"
    );
    assert_eq!(typed(&host, &mut tui, ":set nothere<CR>"), Step::Changed);
    assert_eq!(said(&mut tui), "E518: Unknown option: nothere");
    assert_eq!(typed(&host, &mut tui, ":e nothere<CR>"), Step::Changed);
    assert_eq!(said(&mut tui), "\"nothere\" [New]");
    assert_eq!(typed(&host, &mut tui, ":u<CR>"), Step::Changed);
    assert_eq!(said(&mut tui), "E492: Not an editor command: u", "no `undo`");

    // A run that said nothing leaves the row empty, and the cell it
    // opened is gone again.
    assert_eq!(typed(&host, &mut tui, ":noh<CR>"), Step::Changed);
    assert_eq!(said(&mut tui), "");
}

#[test]
fn a_colon_line_is_a_shell_line() {
    // `:5,10s/a/b/`: the address put back as `--address 5,10`, read
    // once through `Vim::lines_of` and not carried as a second range.
    let (_rig, mut tui, host) = twelve("ex-run-subst");
    assert_eq!(typed(&host, &mut tui, ":5,10s/a/b/<CR>"), Step::Changed);
    let text = lines(&mut tui);
    for (at, line) in text.iter().enumerate() {
        let changed = (4..=9).contains(&at);
        assert_eq!(line.starts_with('b'), changed, "line {at}: {line}");
    }

    // `:w! my file`: the bang and the whole rest, spaces included, as
    // one shell line — `w --bang my file`.
    let (rig, mut tui, host) = over("ex-run-write");
    typed(&host, &mut tui, "ix<Esc>:w! my file<CR>");
    assert_eq!(rig.disk("d/my file"), b"xone a\ntwo a\nthree a\n");

    // `:'<,'>d` from visual: the binding's door puts `'<,'>` on the
    // line as text, and `ex` reads it off the front the same as a
    // typed one.
    let (_rig, mut tui, host) = over("ex-run-visual-delete");
    assert_eq!(typed(&host, &mut tui, "Vj:d<CR>"), Step::Changed);
    assert_eq!(lines(&mut tui)[..1], ["three a"]);

    // `:ls /module | grep coreutils`: a first token no name of Vim's
    // begins is the shell's own line, whole — the `|` its own and not
    // Vim's to read at all.
    let (_rig, mut tui, host) = over("ex-run-pipe");
    assert_eq!(typed(&host, &mut tui, ":ls /module<CR>"), Step::Changed);
    let shown = lines(&mut tui);
    assert!(shown.iter().any(|row| row.trim_end() == "coreutils"), "{shown:?}");
    typed(&host, &mut tui, "q");
    assert_eq!(
        typed(&host, &mut tui, ":ls /module | grep \"coreutils\"<CR>"),
        Step::Changed
    );
    assert_eq!(said(&mut tui), "coreutils", "the pipe filters it");
}

/// `:{range}w [FILE]`, as nvim 0.12.5 has it (the oracle table in
/// tmp/ranged-write-evidence/00-oracle.md): the lines the address
/// names, each ended by its newline, written to FILE and nothing
/// else, while the draft, its source and its modified flag stay
/// exactly as they were. A write is not a save.
#[test]
fn a_ranged_write_writes_its_lines_and_leaves_the_draft_alone() {
    let (rig, mut tui, host) = over("ex-range-write");

    assert_eq!(typed(&host, &mut tui, ":2,3w out<CR>"), Step::Changed);
    assert_eq!(said(&mut tui), "written");
    assert_eq!(rig.disk("d/out"), b"two a\nthree a\n");
    assert_eq!(rig.disk("d/note"), b"one a\ntwo a\nthree a\n");
    assert_eq!(lines(&mut tui)[..3], ["one a", "two a", "three a"]);

    // A file that is there already is E13 and takes nothing; the
    // bang writes over it, as `:w! NAME` does.
    assert_eq!(typed(&host, &mut tui, ":1w out<CR>"), Step::Changed);
    assert_eq!(said(&mut tui), "E13: File exists (add ! to override)");
    assert_eq!(rig.disk("d/out"), b"two a\nthree a\n");
    assert_eq!(typed(&host, &mut tui, ":1w! out<CR>"), Step::Changed);
    assert_eq!(said(&mut tui), "written");
    assert_eq!(rig.disk("d/out"), b"one a\n");

    // The modified flag is the draft's own: an insert this write
    // carried to another file is still unsaved here, and `:q`
    // refuses it as it would have before the write.
    assert_eq!(typed(&host, &mut tui, "ix<Esc>:2,3w! out<CR>"), Step::Changed);
    assert_eq!(rig.disk("d/out"), b"two a\nthree a\n");
    assert_eq!(rig.disk("d/note"), b"one a\ntwo a\nthree a\n");
    assert_eq!(typed(&host, &mut tui, ":q<CR>"), Step::Changed);
    let e37 = "E37: No write since last change (add ! to override)";
    assert_eq!(said(&mut tui), e37);
}

/// The two refusals nvim words for a range: E140 for a partial buffer
/// with no file of its own to go to, E481 for a range on a name whose
/// grammar has none.
#[test]
fn a_range_with_no_file_is_e140_and_a_range_on_edit_is_e481() {
    let (rig, mut tui, host) = over("ex-range-refused");

    assert_eq!(typed(&host, &mut tui, "ix<Esc>:2,3w<CR>"), Step::Changed);
    assert_eq!(said(&mut tui), "E140: Use ! to write partial buffer");
    assert_eq!(rig.disk("d/note"), b"one a\ntwo a\nthree a\n");

    // nvim's test is a partial draft over *the draft's own file*,
    // which a name reaches as well as an empty one: E140 either way,
    // and E13 belongs to another file that is there already.
    assert_eq!(typed(&host, &mut tui, ":2,3w note<CR>"), Step::Changed);
    assert_eq!(said(&mut tui), "E140: Use ! to write partial buffer");
    assert_eq!(rig.disk("d/note"), b"one a\ntwo a\nthree a\n");

    // The bang writes the range over the draft's own file, which is
    // what nvim's `:{range}w!` leaves on disk; the draft is untouched.
    assert_eq!(typed(&host, &mut tui, ":2,3w!<CR>"), Step::Changed);
    assert_eq!(said(&mut tui), "written");
    assert_eq!(rig.disk("d/note"), b"two a\nthree a\n");
    assert_eq!(lines(&mut tui)[..3], ["xone a", "two a", "three a"]);

    // `:e` and reovim's own `:explore` take no range at all.
    assert_eq!(typed(&host, &mut tui, ":2,3e<CR>"), Step::Changed);
    assert_eq!(said(&mut tui), "E481: No range allowed");
    assert_eq!(typed(&host, &mut tui, ":2,3explore<CR>"), Step::Changed);
    assert_eq!(said(&mut tui), "E481: No range allowed");
    assert_eq!(lines(&mut tui)[..3], ["xone a", "two a", "three a"]);

    // The bang takes the draft's own file by name too.
    assert_eq!(typed(&host, &mut tui, ":1w! note<CR>"), Step::Changed);
    assert_eq!(said(&mut tui), "written");
    assert_eq!(rig.disk("d/note"), b"xone a\n");
}

#[test]
fn an_own_file_range_write_updates_the_guard_without_publishing() {
    let (rig, mut tui, host) = over("ex-range-then-whole");
    for (command, first) in
        [(":1w!<CR>", "xone a"), (":2w! note<CR>", "xxone a")]
    {
        typed(&host, &mut tui, "0ix<Esc>");
        typed(&host, &mut tui, command);
        assert_eq!(said(&mut tui), "written");
        typed(&host, &mut tui, ":q<CR>");
        assert!(said(&mut tui).starts_with("E37:"));
        typed(&host, &mut tui, ":w<CR>");
        assert_eq!(said(&mut tui), "written");
        assert_eq!(
            rig.disk("d/note"),
            format!("{first}\ntwo a\nthree a\n").as_bytes()
        );
    }
}

/// What a range whose second line stands above its first says, and
/// what a write says of a source the tree will not let it reach.
const E493: &str = "E493: Backwards range given";
const DENIED: &str = "E212: Can't open file for writing: Denied";

/// `path`'s permission bits: the one shape a read-only file has here,
/// there being no mode in `Info` to set or read.
fn mode(path: &std::path::Path, bits: u32) {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(bits))
        .unwrap();
}

/// nvim asks `Backwards range given, OK to swap (y/n)?` and, where it
/// cannot ask — `nvim --headless -c '5,2d'` — refuses with
/// `E493: Backwards range given: 5,2d` and runs nothing. A question
/// is a door this resolver has not, so it refuses; the command text
/// nvim appends is the whole `:` line, which the one resolver never
/// sees.
#[test]
fn a_backwards_range_is_refused_and_runs_nothing() {
    let (rig, mut tui, host) = twelve("ex-backwards-range");
    let whole: Vec<String> = (1..=12).map(|n| format!("a {n}")).collect();

    assert_eq!(typed(&host, &mut tui, ":5,2d<CR>"), Step::Changed);
    assert_eq!(said(&mut tui), E493);
    assert_eq!(lines(&mut tui)[..whole.len()], whole);

    // `;` moves the base the second item reads from and is a range
    // like any other: nvim refuses `:5;2d` the same way.
    assert_eq!(typed(&host, &mut tui, ":5;2d<CR>"), Step::Changed);
    assert_eq!(said(&mut tui), E493);
    assert_eq!(lines(&mut tui)[..whole.len()], whole);

    // Every bin reads the one resolver, so a `:s` and a `:w` over the
    // same range are refused there and never run.
    assert_eq!(typed(&host, &mut tui, ":3,1s/a/A/<CR>"), Step::Changed);
    assert_eq!(said(&mut tui), E493);
    assert_eq!(typed(&host, &mut tui, ":3,1w out<CR>"), Step::Changed);
    assert_eq!(said(&mut tui), E493);
    assert_eq!(lines(&mut tui)[..whole.len()], whole);
    assert!(!rig.dir().join("d/out").exists());

    // The ends in order are no backwards range, and one line is not
    // above itself.
    assert_eq!(typed(&host, &mut tui, ":2,2d<CR>"), Step::Changed);
    assert_eq!(said(&mut tui), "");
    let expected: Vec<_> =
        whole.into_iter().filter(|row| row != "a 2").collect();
    assert_eq!(lines(&mut tui)[..expected.len()], expected);
}

/// A bare `:s` repeats the last substitute whole — nvim's `:&` — and
/// the word it says of a pattern it does not find names that pattern,
/// which the last searched one need not be. The corpus pins the text
/// these leave; what they say is the host's to show.
#[test]
fn a_bare_substitute_repeats_the_last_one_and_names_its_own_pattern() {
    let (_rig, mut tui, host) = over("ex-bare-substitute");

    assert_eq!(typed(&host, &mut tui, ":1s/one/1<CR>"), Step::Changed);
    assert_eq!(lines(&mut tui)[..3], ["1 a", "two a", "three a"]);

    // An address pattern moves the last searched pattern and leaves
    // the last substitute where it stands; the repeat reads that one,
    // and the word names what it looked for.
    assert_eq!(typed(&host, &mut tui, ":/three/<CR>"), Step::Changed);
    assert_eq!(typed(&host, &mut tui, ":2s<CR>"), Step::Changed);
    assert_eq!(said(&mut tui), "E486: Pattern not found: one");
    assert_eq!(lines(&mut tui)[..3], ["1 a", "two a", "three a"]);

    // And where it does find it, it puts the replacement back.
    assert_eq!(typed(&host, &mut tui, ":1s/a/A/<CR>"), Step::Changed);
    assert_eq!(typed(&host, &mut tui, ":2s<CR>"), Step::Changed);
    assert_eq!(said(&mut tui), "");
    assert_eq!(lines(&mut tui)[..3], ["1 A", "two A", "three a"]);
}

/// The filesystem denies both plain and forced writes.
#[test]
fn a_write_the_tree_denies_keeps_the_cause() {
    let (rig, mut tui, host) = over("ex-readonly");
    let dir = rig.dir().join("d");
    let file = dir.join("note");
    let whole: &[u8] = b"one a\ntwo a\nthree a\n";

    // Both bits matter: a file no `write` may open, in a directory no
    // temporary may be made in, so the rename `replace` would do has
    // nowhere to stand either.
    mode(&file, 0o444);
    mode(&dir, 0o555);
    let plain = typed(&host, &mut tui, "x:w<CR>");
    let said_plain = said(&mut tui);
    let banged = typed(&host, &mut tui, ":w!<CR>");
    let said_banged = said(&mut tui);
    mode(&dir, 0o755);
    mode(&file, 0o644);

    assert_eq!(plain, Step::Changed);
    assert_eq!(said_plain, "E505: \"note\" is read-only (add ! to override)");
    assert_eq!(banged, Step::Changed);
    assert_eq!(said_banged, DENIED);
    assert_eq!(rig.disk("d/note"), whole);
    assert_eq!(lines(&mut tui)[..3], ["ne a", "two a", "three a"]);
}

/// A selection is an address like any other: the `'<,'>` the binding
/// puts on the line names the lines the write takes.
#[test]
fn a_selection_writes_the_lines_it_covers() {
    let (rig, mut tui, host) = over("ex-visual-write");

    assert_eq!(typed(&host, &mut tui, "Vj:w sel<CR>"), Step::Changed);
    assert_eq!(said(&mut tui), "written");
    assert_eq!(rig.disk("d/sel"), b"one a\ntwo a\n");
    assert_eq!(rig.disk("d/note"), b"one a\ntwo a\nthree a\n");
}

#[test]
fn a_name_of_vims_own_runs_from_outside_every_frame_of_its_own() {
    let (rig, mut tui, host) = over("ex-outside");
    assert_eq!(typed(&host, &mut tui, "ix<Esc>"), Step::Changed);

    // Nothing of Vim's is on the stack here: the call comes in from a
    // Client of its own, takes the state afresh, and writes the file
    // the region is editing.
    let ctx = host.own();
    assert_eq!(
        common::command(
            &ctx,
            "write",
            vec![("path", reovim_sdk::dynamic::Value::Utf8(String::new())),]
        ),
        "writing",
        "the command returns once the job starts"
    );
    tui.tick().unwrap();
    common::settled(&host, &mut tui);
    assert_eq!(rig.disk("d/note"), b"xone a\ntwo a\nthree a\n");
}

#[test]
fn an_abbreviation_is_a_name_on_path() {
    let (_rig, mut tui, host) = over("ex-abbreviation");

    // `se` is `set`'s own abbreviation, registered under
    // `/self/vim/bin` as an exact name and not resolved at the call
    // by any prefix: the shell's lookup finds it directly, and the
    // option it sets is the same `:set ic` would.
    assert_eq!(cat(&host, "options/ignorecase"), "0\n");
    assert_eq!(typed(&host, &mut tui, ":se ic<CR>"), Step::Changed);
    assert_eq!(cat(&host, "options/ignorecase"), "1\n");
}

/// Ex address syntax stays in the engine. The host quotes the final
/// command argument, without reintroducing the retired Ex parser.
#[test]
fn the_host_holds_no_parser() {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let gone = ["typed", "expanded", "positionals", "ranged"];
    let mut files = vec![src];
    while let Some(file) = files.pop() {
        if file.is_dir() {
            files.extend(
                std::fs::read_dir(file)
                    .unwrap()
                    .map(|entry| entry.unwrap().path()),
            );
            continue;
        }
        let text = std::fs::read_to_string(&file).unwrap();
        for name in gone {
            let declared = format!("fn {name}(");
            assert!(
                !text.contains(&declared),
                "{} still declares {declared}",
                file.display()
            );
        }
    }
}

/// E481 for a range on a name whose declaration has no `address`
/// field at all, which is the general form of the one `:e` and
/// `:explore` used to declare a field nobody read for: the shell
/// Misses on a flag the record lacks, and the host, whose own word
/// `--address` is, words that Miss as nvim words it — `set`, `ls`
/// and reovim's own `search` alike.
#[test]
fn a_range_on_a_name_with_no_address_is_e481() {
    let (_rig, mut tui, host) = over("ex-no-address");

    // Typed, and from a selection, which puts `'<,'>` on the line.
    assert_eq!(typed(&host, &mut tui, ":'<lt>,'>set ic<CR>"), Step::Changed);
    assert_eq!(said(&mut tui), "E481: No range allowed");
    assert_eq!(typed(&host, &mut tui, "Vj:set ic<CR>"), Step::Changed);
    assert_eq!(said(&mut tui), "E481: No range allowed");
    assert_eq!(typed(&host, &mut tui, ":1,2buffers<CR>"), Step::Changed);
    assert_eq!(said(&mut tui), "E481: No range allowed");
    assert_eq!(typed(&host, &mut tui, ":1,2search a<CR>"), Step::Changed);
    assert_eq!(said(&mut tui), "E481: No range allowed");

    // A name PATH does not hold is E492 first, as nvim has it: the
    // range is never read at all.
    assert_eq!(typed(&host, &mut tui, ":1,2nosuch<CR>"), Step::Changed);
    assert!(said(&mut tui).starts_with("E492:"), "the name is read first");

    // And a name that does declare one takes it.
    assert_eq!(typed(&host, &mut tui, ":1,2d<CR>"), Step::Changed);
    assert_eq!(said(&mut tui), "");
    assert_eq!(lines(&mut tui)[..1], ["three a"]);
}

/// A quote char in an argument is text, by Vim's rule and not the
/// shell's: the declaration says the field takes the rest of the line,
/// so nothing tokenizes it and nothing takes a `'` for an opening
/// quote.
///
/// nvim reads `"` as the start of an Ex comment for the names whose
/// argument is a file name (`:w a"b` writes `a`); that is a fact of
/// Vim's own grammar, per name, and the engine's `ex` lexes none of
/// it — so here the `"` is part of the name, which is the shell
/// reading no quote and nothing more.
#[test]
fn a_quote_in_an_argument_is_text() {
    let (rig, mut tui, host) = over("ex-quotes");

    assert_eq!(typed(&host, &mut tui, "ggcconed<Esc>"), Step::Changed);
    assert_eq!(typed(&host, &mut tui, ":s/oned/don't/<CR>"), Step::Changed);
    assert_eq!(said(&mut tui), "");
    assert_eq!(lines(&mut tui)[0], "don't");
    assert_eq!(typed(&host, &mut tui, ":s/don't/X/<CR>"), Step::Changed);
    assert_eq!(said(&mut tui), "");
    assert_eq!(lines(&mut tui)[0], "X");

    // A path with an apostrophe in it, and one with a quote char and
    // a blank, each one name.
    assert_eq!(typed(&host, &mut tui, ":w it's.txt<CR>"), Step::Changed);
    assert_eq!(said(&mut tui), "written");
    assert_eq!(rig.disk("d/it's.txt"), b"X\ntwo a\nthree a\n");
    assert_eq!(typed(&host, &mut tui, ":w \"a b\"<CR>"), Step::Changed);
    assert_eq!(said(&mut tui), "written");
    assert_eq!(rig.disk("d/\"a b\""), b"X\ntwo a\nthree a\n");

    // `|` in the rest of the line is the line's own and cuts no
    // stage: the corpus case `global-bar-blank` is nvim's own answer
    // for the same line.
    assert_eq!(typed(&host, &mut tui, "ggccx | y<Esc>"), Step::Changed);
    assert_eq!(typed(&host, &mut tui, ":g/x | y/d<CR>"), Step::Changed);
    assert_eq!(lines(&mut tui)[..2], ["two a", "three a"]);
}

#[test]
fn a_plain_status_keeps_pipeline_bytes_unchanged() {
    let (rig, mut tui, host) = over("ex-presentation");
    let bytes = b"\x1b[7mhi\x1b[0m\n";
    rig.file("d/painted", bytes);
    typed(&host, &mut tui, ":cat painted<CR>");
    assert_eq!(said(&mut tui), "hi");
    typed(&host, &mut tui, ":cat painted | put copied<CR>");
    assert_eq!(rig.disk("d/copied"), bytes);
}
