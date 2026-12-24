//! A text that is not UTF-8 is shown and never edited.

mod common;

use common::{Vim, edits, typed};
use reovim_client_api::resolver::Reply;
use reovim_client_api::{mode, reply};
use reovim_kernel_interface::Rd;
use reovim_plugin_vim::windows::WindowStart;
use reovim_plugin_vim::{E21, Effect, NOT_UTF8, PageWant, Paging, edited};

const LATIN: &[u8] = b"\xba123456\ncaf\xe9 (two words)\n\nlast\xe2\x82";

/// Every way to change a text by keys, from Normal mode.
const CHANGES: &[&str] = &[
    "rY",
    "x",
    "X",
    "3x",
    "~",
    "J",
    "p",
    "P",
    "\"ap",
    "3p",
    "D",
    "dd",
    "ddp",
    "dw",
    "\"bdw",
    "\"Add",
    "d2j",
    "d`a",
    "di(",
    "cc",
    "cwnew<Esc>",
    "C!<Esc>",
    "sQ<Esc>",
    "S!<Esc>",
    "iQ<Esc>",
    "3iQ<Esc>",
    "A!<Esc>",
    "I!<BS><Esc>",
    "GA<CR><Esc>",
    "oab<Esc>",
    "Oab<Esc>",
    "RXY<BS><Esc>",
    "3Rz<Esc>",
    "a<BS><Esc>",
    "gUU",
    "g~w",
    ">>",
    "<lt><lt>",
    "vd",
    "vjp",
    "v$rZ",
    "Vjd",
    "VjJ",
    "vU",
    "<C-v>jd",
    "<C-v>jIab<Esc>",
    "<C-v>j$Aab<Esc>",
    "<C-v>jc!<Esc>",
    "<C-v>j>",
    "gJ",
    "vgU",
    "vgu",
    "vg~",
    "vjgJ",
    "vC!<Esc>",
    "vD",
    "vS!<Esc>",
    "vR!<Esc>",
    "vX",
    "v3p",
    "Vj3P",
    "<C-v>jgU",
    "<C-v>jD",
    "<C-v>jC!<Esc>",
    "zfjdd",
    "zfjiQ<Esc>",
];

fn latin() -> Vim {
    let mut vim = Vim::default();
    // A register, a mark, a change for `.` and one for `u`, all made
    // while the text was UTF-8.
    vim.loaded(b"one two\nthree\n");
    typed(&mut vim, "\"ayw\"cyyjx");
    vim.loaded(LATIN);
    typed(&mut vim, "ggjlmaggl");
    vim
}

/// All that a refused change leaves alone.
fn kept(vim: &Vim) -> Vec<String> {
    let mut kept: Vec<_> =
        "\"0123-abc".chars().map(|name| vim.stored(name)).collect();
    kept.push(vim.text().into());
    kept
}

#[test]
fn a_change_of_such_a_text_leaves_text_registers_and_repeat_alone() {
    for keys in CHANGES {
        let mut vim = latin();
        let before = (kept(&vim), vim.position());
        assert_eq!(edits(&mut vim, keys), [], "{keys}");
        assert_eq!(kept(&vim), before.0, "{keys}");
        assert_eq!(vim.state().mode, mode::NORMAL, "{keys}");
        assert_eq!(vim.state().showcmd, "", "{keys}");
        // `.` still repeats the `x` of before, on a text it can edit.
        vim.loaded(b"abc\n");
        typed(&mut vim, "gg0.");
        assert_eq!(vim.text(), "bc\n", "{keys}");
    }
}

#[test]
fn a_change_of_a_text_that_takes_none_is_refused_before_it_begins() {
    for keys in CHANGES {
        // What an insert would take is left out: it would be commands.
        let taken =
            ["Q", "!", "new", "ab", "XY", "z<", "<CR>", "<BS>", "<Esc>"];
        let ends = taken.iter().filter_map(|text| keys.find(text)).min();
        let begins = &keys[..ends.unwrap_or(keys.len())];
        let mut vim = Vim::default();
        vim.loaded(b"one two\nthree\n\nlast (a)");
        typed(&mut vim, "\"ayw\"cyyjxggjlmaggl");
        vim.modifiable(false);
        let before = kept(&vim);
        assert_eq!(edits(&mut vim, begins), [], "{keys}");
        assert_eq!(kept(&vim), before, "{keys}");
        assert_eq!(vim.state().mode, mode::NORMAL, "{keys}");
        assert_eq!(vim.saying(), E21, "{keys}");
        vim.modifiable(true);
        vim.loaded(b"abc\n");
        typed(&mut vim, "gg0.");
        assert_eq!(vim.text(), "bc\n", "{keys}");
    }
}

#[test]
fn a_text_that_takes_no_change_is_still_read() {
    let mut vim = Vim::default();
    vim.loaded("one \u{fffd}\n".as_bytes());
    vim.modifiable(false);
    typed(&mut vim, "yyw");
    assert_eq!(vim.saying(), "");
    assert_eq!(vim.stored('0'), "one \u{fffd}\n");
    assert_eq!(vim.position(), (0, 4));
}

#[test]
fn a_refused_change_says_what_edits_the_bytes_and_stays_in_place() {
    for keys in ["rY", "x", "p", "dd", "J", "o", "cw", "Vp", "iQ", "RQ"] {
        let mut vim = latin();
        let before = vim.position();
        typed(&mut vim, keys);
        assert_eq!(vim.saying(), NOT_UTF8, "{keys}");
        assert_eq!(vim.position(), before, "{keys}");
    }
}

#[test]
fn a_command_and_a_clipboard_put_are_refused() {
    let mut vim = latin();
    let before = kept(&vim);
    let Effect::Clipboard(continuation) = typed(&mut vim, "\"+p") else {
        panic!("a put waits for the clipboard");
    };
    let text = String::from("clip");
    let kind = reply::PASTED;
    vim.reply(&Reply { continuation, kind, text, error: 0 });
    assert_eq!(vim.saying(), NOT_UTF8);
    let effect = vim.ran(|vim| vim.replace(0, 3, "Y".into()));
    assert_eq!(effect, Effect::Moved);
    assert_eq!(vim.saying(), NOT_UTF8);
    assert_eq!(vim.fixed_eol(), None);
    assert_eq!(kept(&vim), before);
}

#[test]
fn a_yank_goes_on_and_says_when_it_is_not_the_bytes() {
    let mut vim = latin();
    typed(&mut vim, "gg0lyw");
    assert_eq!(vim.stored('"'), "123456");
    assert_ne!(vim.saying(), "not UTF-8: yanked with \u{fffd} in it");
    typed(&mut vim, "yy");
    assert_eq!(vim.stored('"'), "\u{fffd}123456\n");
    assert_eq!(vim.saying(), "not UTF-8: yanked with \u{fffd} in it");
}

#[test]
fn lines_of_such_a_text_are_its_bytes() {
    let vim = latin();
    assert_eq!(vim.text_of((0, 0)), b"\xba123456\n");
    assert_eq!(vim.text_of((1, 2)), b"caf\xe9 (two words)\n\n");
    assert_eq!(vim.text_of((3, 3)), b"last\xe2\x82");
    assert_eq!(vim.text_of((0, 3)), LATIN);
}

#[test]
fn a_replacement_character_of_the_file_and_a_nul_are_edited() {
    let mut vim = Vim::default();
    vim.loaded("\u{fffd}a\0b\n".as_bytes());
    typed(&mut vim, "xlx");
    assert_eq!(vim.text(), "ab\n");
    assert_eq!(vim.stored('"'), "\0");
    // The same shown text again, from another file's bytes.
    vim.loaded("\u{fffd}\n".as_bytes());
    vim.loaded(b"\xba\n");
    typed(&mut vim, "x");
    assert_eq!(vim.text(), "\u{fffd}\n");
    vim.loaded("\u{fffd}\n".as_bytes());
    typed(&mut vim, "x");
    assert_eq!(vim.text(), "\n");
}

#[test]
fn any_keys_leave_such_a_text_as_it_was() {
    const KEYS: &[&str] = &[
        "h", "j", "k", "l", "w", "b", "e", "0", "$", "gg", "G", "%", "v", "V",
        "<C-v>", "o", "O", "i", "a", "A", "I", "R", "x", "D", "d", "c", "y",
        "p", "P", "J", "r", "~", ">", "<lt>", "iw", "a(", "gU", "3", "\"a",
        ".", "qa", "q", "@a", "gv", "s", "é", "<CR>", "<BS>", "<Esc>", "<Esc>",
        "<Left>", "<Right>", "u", "ma", "`a",
    ];
    // SplitMix64.
    let mut seed = 89_u64;
    let mut any = || {
        seed = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let z = (seed ^ (seed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        KEYS[usize::try_from((z ^ (z >> 31)) % KEYS.len() as u64).unwrap()]
    };
    let shown = String::from_utf8_lossy(LATIN);
    for _ in 0..300 {
        let mut vim = latin();
        let run: String = (0..40).map(|_| any()).collect();
        assert_eq!(edits(&mut vim, &run), [], "{run}");
        assert_eq!(vim.text(), shown, "{run}");
    }
}

/// A text that turns UTF-8 again in the middle of an insert, as when a
/// peer mends its bytes, owes nothing to the refused change.
#[test]
fn a_refused_change_leaves_nothing_for_the_next_one() {
    let mut vim = Vim::default();
    // No indent is taken back from a line that was never opened.
    vim.loaded(b"    \xba\n");
    typed(&mut vim, "o");
    vim.loaded(b"    a\n");
    assert_eq!(edits(&mut vim, "A<Esc>"), []);
    // The insert is its own undo step.
    vim.loaded(b"\xba\n");
    typed(&mut vim, "ggiQ");
    vim.loaded(b"a\n");
    assert_eq!(edits(&mut vim, "Z"), [edited(0, 0, "Z".into(), false)]);
    typed(&mut vim, "<Esc>");
    // Nor is it typed on the other lines of a block.
    vim.loaded(b"\xba\nb\n");
    typed(&mut vim, "gg<C-v>jIQ");
    vim.loaded(b"a\nb\n");
    typed(&mut vim, "Z<Esc>");
    assert_eq!(vim.text(), "Za\nb\n");
}

#[test]
fn undo_after_a_refused_change_returns_to_the_change_undone() {
    let refusals: [fn(&mut Vim); 2] = [
        |vim| {
            typed(vim, "ggjl");
            vim.ran(|vim| vim.substitute((0, 0), "b/x/"));
        },
        |vim| {
            typed(vim, "gglvjp");
        },
    ];
    for refused in refusals {
        let mut vim = Vim::default();
        vim.loaded(b"one\n");
        typed(&mut vim, "yw");
        vim.loaded(b"ab\ncd\n\xba\n");
        refused(&mut vim);
        assert_eq!(vim.saying(), NOT_UTF8);
        vim.loaded(b"ab\ncd\ne\n");
        // The next key is a change: any other forgets the refused one.
        assert_eq!(vim.position(), (1, 1));
        typed(&mut vim, "x0");
        assert_eq!(typed(&mut vim, "u"), Effect::Undo);
        vim.loaded(b"ab\ncd\ne\n");
        assert_eq!(vim.position(), (1, 1));
    }
}

#[test]
fn a_buffer_no_window_is_in_turns_such_and_back() {
    let start = |bytes| WindowStart {
        window: Rd(2),
        origin: Some(Rd(1)),
        buffer: Rd(21),
        source: None,
        bytes,
        rows: 10,
        line: 0,
    };
    let mut vim = Vim::default();
    vim.opened(Rd(20), None, b"one\n", 10, 0, None);
    vim.bind_window(Rd(1)).unwrap();
    vim.prepare_window(start(b"\xba\n")).unwrap();
    vim.activate_window(Rd(2)).unwrap();
    assert_eq!(edits(&mut vim, "x"), []);
    vim.activate_window(Rd(1)).unwrap();
    // The same shown text, now the file's own.
    vim.refresh_window(Rd(2), "\u{fffd}\n".as_bytes()).unwrap();
    vim.activate_window(Rd(2)).unwrap();
    assert_eq!(edits(&mut vim, "x").len(), 1);
    vim.activate_window(Rd(1)).unwrap();
    vim.refresh_window(Rd(2), b"\xba\n").unwrap();
    vim.activate_window(Rd(2)).unwrap();
    assert_eq!(edits(&mut vim, "x"), []);
}

#[test]
fn a_refused_change_leaves_the_cursor_on_a_character() {
    let mut vim = latin();
    typed(&mut vim, "gg0$");
    let last = vim.position();
    for keys in ["0v$d", "0v$J", "0v$y$v$rZ"] {
        typed(&mut vim, keys);
        assert_eq!(vim.position(), last, "{keys}");
    }
}

#[test]
fn a_page_loaded_over_such_a_text_is_edited() {
    let mut vim = latin();
    let page = Paging { first: 0, rows: 2, stride: 4 };
    let want = PageWant { line: 0, want: 0, top: 0 };
    vim.loaded_page(page, b"aaa\nbbb\n", &want).unwrap();
    assert_eq!(edits(&mut vim, "rZ").len(), 1);
}
