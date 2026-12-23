//! `.` after a Visual change, and the count before a selection. Every
//! row is what Neovim 0.13.0 leaves.
mod common;

use common::{Vim, fed, on, tapped, typed};
use reovim_client_api::resolver::Reply;
use reovim_client_api::{Key, reply};
use reovim_plugin_vim::{Effect, Filled, Mode, Visual};

fn after(text: &str, keys: &str) -> Vim {
    let mut vim = on(text);
    typed(&mut vim, keys);
    vim
}

fn check(rows: &[(&str, &str, &str)]) {
    for (text, keys, left) in rows {
        assert_eq!(after(text, keys).text(), *left, "{text:?} {keys}");
    }
}

#[test]
fn a_refused_key_is_not_typed_again() {
    check(&[
        ("ab\ncd\nef\n", "Vk>.", "\t\tab\ncd\nef\n"),
        // Nor where it could move.
        ("ab\ncd\nef\n", "Vk>j.", "\tab\n\tcd\nef\n"),
        ("ab\ncd\nef\n", "Vfz>.", "\t\tab\ncd\nef\n"),
        ("ab\ncd\nef\ngh\n", "V9k>.", "\t\tab\ncd\nef\ngh\n"),
        // The keys on either side of it are.
        ("ab\ncd\nef\n", "Vkj>.", "\t\tab\n\t\tcd\nef\n"),
        ("ab\ncd\nef\ngh\n", "Vkd.", "ef\ngh\n"),
        ("abcd\nefgh\nij\n", "vhld.", "\nefgh\nij\n"),
        ("ab cd\nef\n", "G0vldgg0.", " cd\n\n"),
    ]);
}

#[test]
fn a_refused_object_is_not_typed_again() {
    check(&[
        ("ab(x)\ncd\n", "lvi[dj0.", "a(x)\nd\n"),
        ("ab(x)\ncd\n", "va\"d.", "(x)\ncd\n"),
    ]);
    for keys in ["vi[", "va(", "vi\"", "vit", "Gvjap", "GVip2ip", "v9iw"] {
        assert!(after("ab\n\ncd\n", keys).rung(), "{keys}");
    }
}

#[test]
fn a_refused_key_after_a_register_takes_no_other_key_with_it() {
    let text = "one\ntwo\nthree\nfour\nfive\nsix\nseven\n";
    for (keys, left) in [
        ("V\"ajhd.", "five\nsix\nseven\n"),
        ("V3j\"akkhd.", "five\nsix\nseven\n"),
        ("\"aVjhd.", "five\nsix\nseven\n"),
        ("v\"awfzd.", "hree\nfour\nfive\nsix\nseven\n"),
        ("\"avwfzd.", "hree\nfour\nfive\nsix\nseven\n"),
        // The refused key is the register's first.
        ("V\"ahd.", "three\nfour\nfive\nsix\nseven\n"),
        ("V\"ahjd.", "five\nsix\nseven\n"),
        ("V3\"ahjd.", "five\nsix\nseven\n"),
        ("V\"a3kjd.", "five\nsix\nseven\n"),
        ("V\"a\"bhjd.", "five\nsix\nseven\n"),
        ("v\"aizd.", "e\ntwo\nthree\nfour\nfive\nsix\nseven\n"),
    ] {
        assert_eq!(after(text, keys).text(), left, "{keys}");
    }
}

/// A mark that is not set may be by the time of the `.`.
#[test]
fn a_refused_mark_is_typed_again() {
    let text = "ab cd\nef gh\nij kl\n";
    check(&[
        (text, "v`>Uj.", "AB CD\nEf gh\nij kl\n"),
        (text, "v`[Uj0.", "AB CD\nEf gh\nij kl\n"),
        (text, "v2`>Uj0.", "AB CD\nEf gh\nij kl\n"),
        (text, "v`xUjwmxbb.", "Ab CD\nEF Gh\nij kl\n"),
        (text, "v'xUjjmxk.", "Ab cd\nEF GH\nIj kl\n"),
        // And the refused key after it is not.
        (text, "v`xhUjwmxbb.", "Ab CD\nEF Gh\nij kl\n"),
    ]);
}

#[test]
fn an_operator_with_nothing_to_change_is_still_repeated() {
    check(&[
        ("abc\n\n", "Gvdgg0.", "bc\n\n"),
        ("abc\n\n", "Gv~gg0.", "Abc\n\n"),
        ("ab\ncd\nef\ngh\n", "GVJgg.", "ab cd\nef\ngh\n"),
    ]);
}

#[test]
fn a_visual_join_is_repeated() {
    check(&[
        ("ab\ncd\nef\ngh\n", "vJ.", "ab cd ef\ngh\n"),
        ("ab\ncd\nef\ngh\n", "VjJ.", "ab cd ef\ngh\n"),
    ]);
}

#[test]
fn a_count_goes_before_the_selecting_keys() {
    let seven = "ab\ncd\nef\ngh\nij\nkl\nmn\n";
    let tens = "abcdefghij\nabcdefghij\n";
    check(&[
        (seven, "V>2.", "\t\tab\n\tcd\nef\ngh\nij\nkl\nmn\n"),
        // `2Vj`: twice the two lines, and one more.
        (seven, "Vj>3G2.", "\tab\n\tcd\n\tef\n\tgh\n\tij\n\tkl\n\tmn\n"),
        // `22V`, not `2V`.
        (seven, "2V>2.", "\t\tab\n\t\tcd\n\tef\n\tgh\n\tij\n\tkl\n\tmn\n"),
        (tens, "vld2.", "hij\nabcdefghij\n"),
        (tens, "2<C-v>d2.", "\n\n"),
        // A change without a selection has its count replaced.
        (tens, "3x2.", "fghij\nabcdefghij\n"),
    ]);
}

#[test]
fn a_count_selects_that_many_times_the_last_size() {
    let (v, line, block) = (Visual::Char, Visual::Line, Visual::Block);
    for (keys, kind, position) in [
        ("3v", v, (0, 2)),
        ("9v", v, (0, 8)),
        ("3V", line, (2, 0)),
        ("9V", line, (5, 0)),
        ("2<C-v>", block, (0, 1)),
        ("vly3v", v, (0, 5)),
        ("vlyj3v", v, (1, 2)),
        // The kind is the last one's too.
        ("vlyj2V", v, (1, 2)),
        ("Vjy2v", line, (3, 0)),
        ("Vyl2V", line, (1, 1)),
        // Over more lines only the lines are counted.
        ("vjy3v", v, (5, 0)),
        ("vjlyl2v", v, (3, 1)),
        ("<C-v>jly2v", block, (3, 2)),
        // To the end of the line, as the last one was.
        ("v$yj2v", v, (1, 2)),
        ("<C-v>j$y2<C-v>", block, (3, 2)),
        ("jv$yj2v", v, (2, 6)),
        // A count past all bounds.
        ("Vjy9223372036854775809V", line, (5, 0)),
        // Where a `j` goes from there: whole lines take the column the
        // cursor has, a block its own edge.
        ("Vjy5l1vj", line, (2, 2)),
        ("vllyjj2vj", v, (3, 2)),
        ("<C-v>llllyj1<C-v>j", block, (2, 4)),
        // Leaving a selection is no operator.
        ("vj<Esc>gg02v", v, (0, 1)),
    ] {
        let vim = after("abcdefgh\nij\nklmnop\nqr\nst\nuv\n", keys);
        assert_eq!(vim.mode(), Mode::Visual(kind), "{keys}");
        assert_eq!(vim.position(), position, "{keys}");
    }
}

#[test]
fn a_repeat_leaves_the_wanted_column() {
    // `$` before the `.` is where its `j` goes.
    check(&[(
        "abcdefgh\nab\nabcdefgh\nab\n",
        "vj~2G$.",
        "ABCDEFGH\nAB\nABCDEFGH\nab\n",
    )]);
    // And a macro's. The host runs its `jj`; typed here, they are.
    let keys = "\"ay$2G$@ajjx";
    check(&[("jj\nabc\n\nabcdef\n", keys, "jj\nabc\n\nabcde\n")]);
}

#[test]
fn a_line_selection_reaches_the_end_of_its_line() {
    let mut vim = after("ab\ncd\n", "lVl");
    assert!(!vim.rung());
    assert_eq!(vim.position(), (0, 2));
    typed(&mut vim, "l");
    assert!(vim.rung());
}

/// A word motion that rings, and where it leaves the cursor.
#[test]
fn a_word_motion_out_of_words_rings_at_the_end() {
    for (text, keys, column, rings) in [
        ("ab cd\n", "9e", 4, true),
        ("ab cd\n", "v9e", 5, true),
        ("ab cd\n", "V9e", 5, true),
        ("ab  \n", "ve", 1, false),
        ("ab  \n", "v2e", 4, true),
        // Only a step from the last char is refused, not one over it.
        ("ab cd\n", "9w", 4, false),
        ("ab cd\n", "v9w", 5, false),
        ("ab c\n", "9w", 3, true),
        ("ab c\n", "v9w", 4, true),
        ("ab  \n", "v9w", 4, false),
        ("ab cd\n", "$v9b", 0, false),
        ("ab cd\n", "$v9ge", 0, false),
        ("a cd\n", "$v9ge", 0, true),
        ("ab cd\n", "vb", 0, true),
        ("a\n", "v9w", 1, true),
        ("ab c \n", "v9w", 5, false),
        ("ab c.\n", "v9w", 5, true),
        ("ab c.\n", "v9W", 5, false),
        (",c\n", "$v9ge", 0, true),
        (",c\n", "$v9gE", 0, false),
        (" cd\n", "$v9ge", 0, false),
        ("ab cd\n", "$vw", 5, true),
    ] {
        let mut vim = after(text, keys);
        assert_eq!(vim.position(), (0, column), "{text:?} {keys}");
        assert_eq!(vim.rung(), rings, "{text:?} {keys}");
    }
    for keys in ["G9b", "G9ge"] {
        let mut vim = after("\nab\n", keys);
        assert_eq!((vim.position(), vim.rung()), ((0, 0), true), "{keys}");
    }
}

/// An empty last line is a word to arrive at, and none to leave.
#[test]
fn a_word_motion_arrives_on_an_empty_last_line() {
    for (text, keys, line, rings) in [
        ("one two\nfoo\n\n", "2Gv$w", 2, false),
        ("one two\nfoo\n\n", "2Gv$W", 2, false),
        ("one two\nfoo\n\n", "2Gv$2w", 2, true),
        ("one two\nfoo\n\n", "3Gvw", 2, true),
        ("a\n\n\n", "2Gvw", 2, false),
        ("a\n\n\n", "2Gv2w", 2, true),
    ] {
        let mut vim = after(text, keys);
        assert_eq!(vim.position(), (line, 0), "{text:?} {keys}");
        assert_eq!(vim.rung(), rings, "{text:?} {keys}");
    }
}

/// Too few words for the count still select to the end of the text.
#[test]
fn a_word_object_out_of_words_reaches_the_end() {
    for (keys, position) in
        [("2Gv9iw", (1, 5)), ("2Gvl9aw", (1, 5)), ("v9iw", (1, 5))]
    {
        let mut vim = after("ab cd\nef gh\n", keys);
        assert_eq!((vim.position(), vim.rung()), (position, true), "{keys}");
    }
}

const FINDS: &str = "abc ab\ncd ab e\nabc\nx ab ab\nab\ncdefg\nqab\n";

#[test]
fn a_selection_taken_back_is_repeated_by_size() {
    let rest = "abc\nx ab ab\nab\ncdefg\nqab\n";
    for (keys, first) in [
        ("vl<Esc>gvdj0.", "c ab\n ab e\n"),
        ("vl<Esc>gvld.", "\ncd ab e\n"),
        // `21v`, as nvim puts the count in front of `1v`.
        ("vl<Esc>gvd2.", "cd ab e\n"),
        ("vl<Esc>gvcQ<Esc>j0.", "Qc ab\nQ ab e\n"),
        // One command, and typed again as one.
        ("vl<Esc>dgvj0.", "ab\ncd ab e\n"),
    ] {
        let left = first.to_owned() + rest;
        assert_eq!(after(FINDS, keys).text(), left, "{keys}");
    }
    let block = "c ab\nb e\nc\nx ab ab\nab\ncdefg\nqab\n";
    assert_eq!(after(FINDS, "<C-v>jl<Esc>gvdj0.").text(), block);
}

/// The register is the operator's: the unnamed one is read here, and
/// the one the keys name.
#[test]
fn a_repeat_by_size_keeps_the_register() {
    let rest = "k ab\nxy\n";
    for (keys, first, unnamed, name, named) in [
        ("gv\"adj0.", " cd\n ij\n", "gh", 'a', "gh"),
        ("gv\"Adj0.", " cd\n ij\n", "abgh", 'a', "abgh"),
        // The count may stand on either side of the name, or both.
        ("gv2\"adj0.", " cd\n ij\n", "gh", 'a', "gh"),
        ("gv\"a2dj0.", " cd\n ij\n", "gh", 'a', "gh"),
        ("gv2\"a2dj0.", " cd\n ij\n", "gh", 'a', "gh"),
        ("gv\"a\"zdj0.", " cd\n ij\n", "gh", 'z', "gh"),
        ("gv\"a\"zdj0.", " cd\n ij\n", "gh", 'a', ""),
        ("gv\"zcQ<Esc>j0.", "Q cd\nQ ij\n", "gh", 'z', "gh"),
        ("gv\"_dj0.", " cd\n ij\n", "ab", '-', ""),
        ("gv\"_dj0.P", " cd\nab ij\n", "ab", '-', ""),
        ("gv\"0pj0.", "ab cd\nab ij\n", "gh", '0', "ab"),
        ("gv\"adj0\"z.", " cd\n ij\n", "gh", 'z', ""),
    ] {
        let vim = after("ab cd\ngh ij\nk ab\nxy\n", &["vly", keys].concat());
        assert_eq!(vim.text(), first.to_owned() + rest, "{keys}");
        assert_eq!(vim.stored('"'), unnamed, "{keys}");
        assert_eq!(vim.stored(name), named, "{keys} {name}");
    }
    let vim = after("a\nb\nc\nd\ne\n", "G03V\"ad2G.");
    assert_eq!((vim.text(), vim.stored('a')), ("a\nc\nd\n", "b\n".into()));
}

/// `"+p` waited for the clipboard, and is repeated with its name.
#[test]
fn a_repeat_by_size_keeps_the_clipboard() {
    let mut vim = on("ab cd\ngh ij\n");
    let effect = typed(&mut vim, "vl<Esc>gv\"+p");
    let Effect::Clipboard(continuation) = effect else { panic!("{effect:?}") };
    vim.reply(&Reply {
        continuation,
        kind: reply::PASTED,
        text: String::from("Q"),
        error: 0,
    });
    typed(&mut vim, "j0.");
    assert_eq!(vim.text(), "Q cd\nQ ij\n");
}

/// The line's end and the empty line are the start's own refusals.
#[test]
fn a_counted_start_with_no_room_is_repeated_by_size() {
    check(&[
        ("a\nb\nc\nd\n", "G02V>gg.", "\ta\nb\nc\n\td\n"),
        ("a\nb\nc\nd\ne\n", "G03Vkdgg.", "c\n"),
        ("a\nb\nc\nd\n", "2G03V>gg.", "\ta\n\t\tb\n\t\tc\n\t\td\n"),
        ("\ncd ef\ngh\n", "2v~j.", "\nCd ef\ngh\n"),
        ("\ncd ef\ngh\n", "2v~j2.", "\nCD EF\ngh\n"),
        ("\ncd\ngh\n", "2<C-v>>j.", "\n\tcd\ngh\n"),
        // Past the line's end is one cell more, and `$` is not kept.
        ("abcdefgh\nabcdefgh\n", "$2v~j0.", "abcdefgH\nABCDefgh\n"),
        ("abcdefgh\nabcdefgh\n", "$3v~j0.", "abcdefgH\nABCDEFgh\n"),
    ]);
}

/// `:` and a counted `V` leave the column wanted for the next key.
#[test]
fn a_prompt_or_a_counted_start_keeps_the_wanted_column() {
    for (text, keys, cursor) in [
        ("abcdefg\nabcd\nabcdefg\n", "5lj:x<Esc><Esc>j", (2, 5)),
        ("abcdef\nab\nabcdef\nabcdef\n", "5l2Vj<Esc>", (2, 5)),
        ("abcdefg\nabcdef\nab\n", "5lj2Vk<Esc>", (1, 5)),
        ("abcdefg\nabcdef\nab\n", "5lj2V<Esc>k", (1, 1)),
    ] {
        assert_eq!(after(text, keys).position(), cursor, "{keys}");
    }
}

#[test]
fn a_search_again_that_finds_nothing_is_typed_again() {
    for keys in ["vn~", "vN~", "v3n~"] {
        // The `n` rings again, and here nothing stops at the bell.
        let mut vim = after("ab\nab\n", keys);
        vim.rung();
        typed(&mut vim, "j.");
        assert!(vim.rung(), "{keys}");
    }
}

/// A wait that ends without a match takes only its own command along.
#[test]
fn a_search_that_was_waited_for_in_vain_is_left_out() {
    for end in ["none", "interrupt", "reload"] {
        let mut vim = on("abc\nabc\nabc\n");
        typed(&mut vim, "vl/q<CR>");
        assert!(vim.waiting(), "{end}");
        match end {
            "none" => {
                let epoch = vim.epoch();
                vim.matched(epoch, &[], Filled::Whole);
            }
            "interrupt" => vim.interrupted(),
            _ => {
                vim.loaded(b"abc\nabc\nabcd\n");
            }
        }
        typed(&mut vim, "dj0");
        let keys = ['v', 'l', 'd'].map(Key::Char);
        assert_eq!(vim.key(tapped(Key::Char('.'))), fed(&keys, true), "{end}");
    }
}
