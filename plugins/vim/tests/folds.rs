//! Marker ranges, counted commands and window/edit retention.
mod common;

use common::{Vim, edits, typed};
use reovim_client_api::folds::Closed;
use reovim_kernel_interface::{Error, Rd};
use reovim_plugin_vim::windows::WindowStart;

fn vim(text: &str) -> Vim {
    let mut vim = Vim::default();
    vim.opened(Rd(20), None, text.as_bytes(), 10, 0, None);
    vim.bind_window(Rd(1)).unwrap();
    vim
}

fn closed(vim: &Vim, window: u64) -> Vec<Closed> {
    vim.window_folds(Rd(window)).unwrap().1
}

#[test]
fn nested_counted_close_and_open_match_the_marker_reference() {
    let source =
        "outer {{{\ninner {{{\nleaf\ninner end }}}\nouter end }}}\ntail\n";
    let mut vim = vim(source);
    typed(&mut vim, "jjzc");
    let inner = Closed {
        from: 10,
        to: source.find("outer end").unwrap() as u64,
        line: 1,
        lines: 3,
    };
    assert_eq!(closed(&vim, 1), vec![inner.clone()]);
    typed(&mut vim, "zc");
    let outer = Closed {
        from: 0,
        to: source.find("tail").unwrap() as u64,
        line: 0,
        lines: 5,
    };
    assert_eq!(closed(&vim, 1), vec![outer.clone(), inner.clone()]);
    typed(&mut vim, "zo");
    assert_eq!(closed(&vim, 1), vec![inner.clone()]);
    typed(&mut vim, "zo2zc");
    assert_eq!(closed(&vim, 1), vec![outer, inner]);
    typed(&mut vim, "2zo");
    assert_eq!(closed(&vim, 1), []);
    assert_eq!(vim.text(), source);
}

#[test]
fn numbered_markers_end_at_the_next_same_or_lower_level() {
    let source = "a {{{1\nb {{{3\nc\nd }}}3\ne\nf {{{1\ng\n";
    let mut vim = vim(source);
    typed(&mut vim, "jj3zc");
    assert_eq!(
        closed(&vim, 1),
        vec![
            Closed {
                from: 0,
                to: source.find("f {{{1").unwrap() as u64,
                line: 0,
                lines: 5
            },
            Closed {
                from: 7,
                to: source.find("f {{{1").unwrap() as u64,
                line: 1,
                lines: 4
            },
            Closed {
                from: 7,
                to: source.find("e\n").unwrap() as u64,
                line: 1,
                lines: 3
            },
        ]
    );
    typed(&mut vim, "3zoGzc");
    assert_eq!(
        closed(&vim, 1),
        vec![Closed {
            from: source.find("f {{{1").unwrap() as u64,
            to: source.len() as u64,
            line: 5,
            lines: 2
        },]
    );
}

#[test]
fn unmatched_and_utf8_markers_keep_source_byte_boundaries() {
    let source = "head }}}\n한글 {{{\nb {{{\nc\nd }}}";
    let mut vim = vim(source);
    typed(&mut vim, "jj2zc");
    let ranges = closed(&vim, 1);
    assert_eq!(ranges[0].from, 9);
    assert_eq!(ranges[0].to, source.len() as u64);
    assert_eq!(ranges[0].lines, 4);
    assert_eq!(ranges[1].from, 20);
    assert_eq!(ranges[1].lines, 3);
    let mut zero = vim_zero();
    typed(&mut zero, "zc");
    assert_eq!(closed(&zero, 1), []);
}

fn vim_zero() -> Vim {
    vim("a {{{0\nb\nc }}}0\n")
}

#[test]
fn edits_shift_fold_anchors_and_destroyed_headers_stay_open_after_undo() {
    let source = "before\nhead {{{\ninside\nend }}}\nafter\n";
    let mut vim = vim(source);
    typed(&mut vim, "jzc");
    let generation = vim.window_folds(Rd(1)).unwrap().0;
    vim.ran(|vim| vim.replace(0, 0, "new\n".into()));
    assert_eq!(closed(&vim, 1)[0].from, 11);
    assert!(vim.window_folds(Rd(1)).unwrap().0 > generation);
    let inside = vim.text().find("inside").unwrap();
    vim.ran(|vim| vim.replace(inside, 0, "extra\n".into()));
    assert_eq!(closed(&vim, 1)[0].lines, 4);
    let before_delete = vim.text().to_owned();
    let marker = vim.text().find("{{{").unwrap();
    vim.ran(|vim| vim.replace(marker, 3, String::new()));
    assert_eq!(closed(&vim, 1), []);
    vim.loaded(before_delete.as_bytes());
    assert_eq!(closed(&vim, 1), []);
}

#[test]
fn split_copy_then_independent_close_and_retirement() {
    let mut vim = vim("head {{{\ninside\nend }}}\n");
    vim.copy_window(Rd(1), Rd(2)).unwrap();
    typed(&mut vim, "zc");
    assert_eq!(closed(&vim, 2), []);
    vim.copy_window(Rd(1), Rd(3)).unwrap();
    assert_eq!(closed(&vim, 1), closed(&vim, 3));
    vim.activate_window(Rd(2)).unwrap();
    typed(&mut vim, "iX<Esc>");
    assert_eq!(closed(&vim, 1)[0].from, 0);
    assert_eq!(closed(&vim, 1)[0].to, vim.text().len() as u64);
    vim.close_window(Rd(3)).unwrap();
    assert_eq!(vim.window_folds(Rd(3)), Err(Error::Gone));
}

#[test]
fn single_line_and_duplicate_intervals_are_normalized() {
    let mut single = vim("single {{{ }}}\ntail\n");
    typed(&mut single, "zc");
    assert_eq!(closed(&single, 1), []);
    let mut duplicate = vim("head {{{ {{{\nbody\nend }}} }}}\n");
    typed(&mut duplicate, "2zc");
    let ranges = closed(&duplicate, 1);
    assert_eq!(
        ranges,
        vec![Closed {
            from: 0,
            to: duplicate.text().len() as u64,
            line: 0,
            lines: 3,
        }]
    );
}

#[test]
fn bounded_marker_walk_refuses_overflow_without_truncating_or_editing() {
    let source = "head {{{\nbody\nend }}}\n".repeat(4097);
    let mut vim = vim(&source);
    typed(&mut vim, "zc");
    assert_eq!(closed(&vim, 1), []);
    assert_eq!(vim.fold_candidates(Rd(1), 0, 10), Ok(vec![]));
    assert_eq!(vim.text(), source);
    assert!(vim.notice().2.contains("marker fold limit exceeded"));
}

/// The folds of a text that grows past the limit go, and come back when
/// it shrinks; the window without them is told of once.
#[test]
fn a_text_with_too_many_folds_shows_none_until_it_has_fewer() {
    let fold = "head {{{\nbody\nend }}}\n";
    let mut vim = vim(&fold.repeat(4096));
    typed(&mut vim, "zc");
    assert_eq!(closed(&vim, 1).len(), 1);
    vim.say_folds_left_out(Rd(1)).unwrap();
    assert_eq!(vim.notice().2, "");
    typed(&mut vim, "G2kyGGp");
    assert!(vim.text() == fold.repeat(4097), "one more");
    assert_eq!(closed(&vim, 1), []);
    typed(&mut vim, "ggj");
    assert_eq!(vim.position().0, 1, "the once closed lines are walked");
    vim.set("foldlevel=0");
    assert!(vim.saying().starts_with("No folds"));
    vim.say_folds_left_out(Rd(1)).unwrap();
    assert!(vim.notice().2.starts_with("No folds"));
    let said = vim.notice().0;
    vim.say_folds_left_out(Rd(1)).unwrap();
    assert_eq!(vim.notice().0, said, "once");
    typed(&mut vim, "Gd2kggzc");
    assert_eq!(closed(&vim, 1).len(), 1);
}

#[test]
fn passive_buffer_switch_keeps_the_whole_remembered_window_place() {
    let source = "head {{{\ninside\nend }}}\ntail\n";
    let mut vim = vim(source);
    vim.set("number");
    typed(&mut vim, "jjzc");
    vim.copy_window(Rd(1), Rd(2)).unwrap();
    vim.rebind_window(reovim_plugin_vim::windows::WindowStart {
        window: Rd(2),
        origin: None,
        buffer: Rd(21),
        source: None,
        bytes: b"other\n",
        rows: 10,
        line: 0,
    })
    .unwrap();
    vim.activate_window(Rd(2)).unwrap();
    vim.leave();
    vim.opened(Rd(20), None, source.as_bytes(), 10, 0, None);
    assert_eq!(vim.position(), (2, 0));
    assert!(vim.window_options(Rd(2)).unwrap().number);
    assert_eq!(closed(&vim, 2)[0].lines, 3);
}

#[test]
fn invalid_source_units_are_not_interpreted_as_fold_byte_positions() {
    let mut vim = Vim::default();
    vim.opened(Rd(20), None, b"head \xff {{{\nbody\nend }}}\n", 10, 0, None);
    vim.bind_window(Rd(1)).unwrap();
    typed(&mut vim, "zc");
    assert_eq!(closed(&vim, 1), []);
    assert_eq!(vim.notice().2, "E: this text is not UTF-8 and is not folded");
}

const NESTED: &str = concat!(
    "before\nouter {{{\nouter body\ninner {{{\ninner body\n",
    "deep {{{\ndeep body\ndeep end }}}\ninner end }}}\nouter end }}}\n",
    "between\nsecond {{{\nbody\nend }}}\ntail\n",
);

fn visible(vim: &Vim) -> Vec<(u64, u64)> {
    let ranges = closed(vim, 1);
    ranges
        .iter()
        .filter(|fold| {
            !ranges.iter().any(|parent| {
                parent != *fold
                    && parent.from <= fold.from
                    && parent.to >= fold.to
            })
        })
        .map(|v| (v.line + 1, v.line + v.lines))
        .collect()
}

type ReferenceCase<'a> = (bool, usize, &'a str, usize, u64, &'a [(u64, u64)]);

#[test]
fn marker_controls_match_nvim_counts_levels_and_boundaries() {
    let cases: &[ReferenceCase<'_>] = &[
        (false, 7, "za", 7, 99, &[(6, 8)]),
        (true, 7, "za", 7, 0, &[(4, 9), (12, 14)]),
        (true, 2, "2za", 2, 0, &[(4, 9), (12, 14)]),
        (false, 7, "2za", 7, 99, &[(4, 9)]),
        (true, 7, "2za", 7, 0, &[(6, 8), (12, 14)]),
        (false, 7, "3za", 7, 99, &[(2, 10)]),
        (true, 7, "3za", 7, 0, &[(12, 14)]),
        (false, 1, "zR", 1, 3, &[]),
        (true, 7, "zR", 7, 3, &[]),
        (false, 7, "zM", 7, 0, &[(2, 10), (12, 14)]),
        (true, 1, "zv", 1, 0, &[(2, 10), (12, 14)]),
        (true, 7, "zv", 7, 0, &[(12, 14)]),
        (false, 1, "zj", 2, 99, &[]),
        (false, 7, "zj", 12, 99, &[]),
        (false, 1, "2zj", 4, 99, &[]),
        (true, 1, "2zj", 12, 0, &[(2, 10), (12, 14)]),
        (false, 1, "3zj", 6, 99, &[]),
        (false, 1, "4zj", 12, 99, &[]),
        (false, 1, "zk", 1, 99, &[]),
        (false, 10, "zk", 9, 99, &[]),
        (true, 10, "zk", 10, 0, &[(2, 10), (12, 14)]),
        (false, 15, "zk", 14, 99, &[]),
        (true, 15, "zk", 14, 0, &[(2, 10), (12, 14)]),
        (false, 15, "2zk", 10, 99, &[]),
        (true, 15, "2zk", 10, 0, &[(2, 10), (12, 14)]),
        (false, 15, "3zk", 9, 99, &[]),
    ];
    for &(all_closed, line, key, cursor, level, ranges) in cases {
        let mut vim = vim(NESTED);
        if all_closed {
            typed(&mut vim, "zM");
        }
        let at =
            NESTED.split_inclusive('\n').take(line - 1).map(str::len).sum();
        vim.begin(at);
        typed(&mut vim, key);
        assert_eq!(vim.position().0 + 1, cursor, "{all_closed} {line} {key}");
        assert_eq!(vim.view_options().foldlevel, level, "{key}");
        assert_eq!(visible(&vim), ranges, "{all_closed} {line} {key}");
        assert_eq!(vim.text(), NESTED);
    }
}

#[test]
fn fold_options_validate_reset_and_keep_explicit_overrides() {
    let mut vim = vim(NESTED);
    for (level, ranges) in
        [(0, vec![(2, 10), (12, 14)]), (1, vec![(4, 9)]), (99, vec![])]
    {
        vim.set(&format!("foldlevel={level}"));
        assert_eq!(visible(&vim), ranges);
    }
    vim.set("fdl=0 fdc=3");
    typed(&mut vim, "jzo");
    assert_eq!(visible(&vim), [(4, 9), (12, 14)]);
    vim.set("foldcolumn=2");
    assert_eq!(visible(&vim), [(4, 9), (12, 14)]);
    for invalid in ["fdl=-1", "fdl=4294967296", "fdc=-1", "fdc=10"] {
        vim.set(invalid);
        assert_eq!(vim.view_options().foldlevel, 0);
        assert_eq!(vim.view_options().foldcolumn, 2);
    }
    vim.set("fdl?");
    assert!(vim.notice().2.contains("foldlevel: 0"));
    vim.set("fdc?");
    assert!(vim.notice().2.contains("foldcolumn: 2"));
    vim.set("fdl& fdc&");
    assert_eq!(vim.view_options().foldlevel, 99);
    assert_eq!(vim.view_options().foldcolumn, 0);
    assert_eq!(visible(&vim), []);
}

#[test]
fn newly_discovered_folds_follow_level_without_restoring_old_overrides() {
    let mut vim = vim("head {{{\ninside\nend }}}\ntail\n");
    vim.set("foldlevel=0");
    typed(&mut vim, "zo");
    let at = vim.text().find("inside").unwrap();
    vim.ran(|vim| vim.replace(at, 0, "new\n".into()));
    assert_eq!(closed(&vim, 1), []);
    let at = vim.text().len();
    vim.ran(|vim| vim.replace(at, 0, "new {{{\nend }}}\n".into()));
    assert_eq!(visible(&vim), [(6, 7)]);
    vim.copy_window(Rd(1), Rd(2)).unwrap();
    typed(&mut vim, "zR");
    assert_eq!(visible(&vim), []);
    assert_eq!(vim.window_options(Rd(2)).unwrap().foldlevel, 0);
    assert_eq!(closed(&vim, 2)[0].line, 5);
    vim.activate_window(Rd(2)).unwrap();
    vim.close_window(Rd(1)).unwrap();
    assert_eq!(closed(&vim, 2)[0].line, 5);
}

#[test]
fn an_open_marker_with_no_close_folds_to_the_end() {
    let mut vim = vim("a {{{\nb\nc\n");
    typed(&mut vim, "zc");
    let all = Closed { from: 0, to: 10, line: 0, lines: 3 };
    assert_eq!(closed(&vim, 1), vec![all]);
}

#[test]
fn a_numbered_close_makes_folds_without_an_open_marker() {
    for line in ["a }}}2 b c", "a }}}3 b }}}2 c"] {
        let text = format!("x\n{line}\ny\nz\n");
        let mut vim = vim(&text);
        typed(&mut vim, "zM");
        let all = Closed { from: 2, to: text.len() as u64, line: 1, lines: 3 };
        assert_eq!(closed(&vim, 1), vec![all], "{line}");
    }
}

#[test]
fn moving_down_from_a_closed_last_fold_ending_in_a_wide_character_stays() {
    for (text, method) in [("{{{\n界", "marker"), ("\ta\n\té", "indent")] {
        for keys in ["zMj", "zMdj"] {
            let mut vim = vim(text);
            vim.set(&format!("foldmethod={method}"));
            assert!(!vim.advance_folds(Rd(1)).unwrap().pending);
            typed(&mut vim, keys);
            assert_eq!(closed(&vim, 1).len(), 1, "{method} {keys}");
            assert_eq!(vim.text(), text, "{method} {keys}");
            assert_eq!(vim.position().0, 0, "{method} {keys}");
        }
    }
}

#[test]
fn counted_lines_from_a_closed_last_fold_are_none() {
    for keys in ["zMj2dd", "zMj2cc"] {
        let mut vim = vim("ab\n{{{\ncd\n");
        vim.set("foldmethod=marker");
        assert!(!vim.advance_folds(Rd(1)).unwrap().pending);
        typed(&mut vim, keys);
        assert_eq!(closed(&vim, 1).len(), 1, "{keys}");
        assert_eq!(vim.text(), "ab\n{{{\ncd\n", "{keys}");
        assert_eq!(vim.mode(), reovim_plugin_vim::Mode::Normal, "{keys}");
    }
}

#[test]
fn insert_moves_over_a_closed_fold_that_the_typing_moved() {
    for (keys, line) in [
        ("zMi\u{e9}<Down>", 1),
        ("zMi\u{e9}<Down><Down>", 3),
        ("zMix<CR>y<Down>", 2),
        ("zMGi\u{e9}<Up>", 2),
    ] {
        let mut vim = vim("界\n\ta\n\tb\n界\n");
        vim.set("foldmethod=indent");
        assert!(!vim.advance_folds(Rd(1)).unwrap().pending);
        typed(&mut vim, keys);
        assert_eq!(vim.position().0, line, "{keys}");
    }
}

#[test]
fn a_change_of_several_lines_above_keeps_a_closed_fold_closed() {
    let mut vim = vim("a\na\na\nx {{{\ny\nz }}}\n");
    typed(&mut vim, "3jzcgg<C-v>jcbc<Esc>");
    let all = Closed { from: 8, to: 22, line: 3, lines: 3 };
    assert_eq!(closed(&vim, 1), vec![all.clone()]);
    let edits = edits(&mut vim, "gg<C-v>jx");
    assert_eq!(edits.len(), 2);
    let all = Closed { from: 6, to: 20, ..all };
    assert_eq!(closed(&vim, 1), vec![all]);
}

#[test]
fn a_fold_kept_for_a_buffer_out_of_view_moves_with_its_text() {
    let start = |buffer, bytes| WindowStart {
        window: Rd(2),
        origin: None,
        buffer: Rd(buffer),
        source: None,
        bytes,
        rows: 10,
        line: 0,
    };
    let mut vim = vim("a\nx {{{\ny\nz }}}\n");
    typed(&mut vim, "jzc");
    vim.copy_window(Rd(1), Rd(2)).unwrap();
    vim.rebind_window(start(21, b"other\n")).unwrap();
    typed(&mut vim, "ggOnew<Esc>");
    let text = vim.text().to_string();
    vim.rebind_window(start(20, text.as_bytes())).unwrap();
    let moved = Closed { from: 6, to: 20, line: 2, lines: 3 };
    assert_eq!(closed(&vim, 1), vec![moved.clone()]);
    assert_eq!(closed(&vim, 2), vec![moved]);
}

/// Leaves the Buffer shown for `buffer` with `bytes`, as `:e` does.
fn opens(vim: &mut Vim, buffer: u64, bytes: &str) {
    vim.leave();
    vim.opened(Rd(buffer), None, bytes.as_bytes(), 10, 0, None);
}

/// A window on `text`, its folds closed by `method`.
fn folded(text: &str, method: &str) -> Vim {
    let mut vim = vim(text);
    vim.set(&format!("foldmethod={method}"));
    while vim.advance_folds(Rd(1)).unwrap().pending {}
    typed(&mut vim, "zM");
    vim
}

/// The closed folds' first lines and line counts, once found.
fn found(vim: &mut Vim, window: u64) -> Vec<(u64, u64)> {
    while vim.advance_folds(Rd(window)).unwrap().pending {}
    closed(vim, window).iter().map(|v| (v.line, v.lines)).collect()
}

const INDENT: &str = "界\n\ta\n\tb\n界\n";
const MARKER: &str = "a\nx {{{\ny\nz }}}\nb\n";

/// What another program made of the text, where `ggj` goes before a
/// scan, and the closed folds after it.
type Changed = (&'static str, &'static str, String, usize, Vec<(u64, u64)>);

fn changed_away() -> [Changed; 6] {
    [
        ("indent", INDENT, format!("é{INDENT}"), 1, vec![(1, 2)]),
        ("indent", INDENT, format!("x\ny\n{INDENT}"), 1, vec![(3, 2)]),
        ("indent", INDENT, "é".into(), 0, vec![]),
        ("marker", MARKER, format!("é{MARKER}"), 1, vec![(1, 3)]),
        ("marker", MARKER, format!("n\nm\n{MARKER}"), 1, vec![(3, 3)]),
        ("marker", MARKER, "é\n".into(), 0, vec![]),
    ]
}

#[test]
fn a_file_changed_while_out_of_view_comes_back_with_its_folds() {
    for (method, old, new, line, folds) in changed_away() {
        let mut vim = folded(old, method);
        opens(&mut vim, 21, "other\n");
        opens(&mut vim, 20, &new);
        typed(&mut vim, "ggj");
        assert_eq!(vim.position().0, line, "{method} {new:?}");
        assert_eq!(found(&mut vim, 1), folds, "{method} {new:?}");
    }
}

#[test]
fn a_file_changed_before_a_refused_open_keeps_its_folds_on_its_lines() {
    for (method, old, new, line, folds) in changed_away() {
        let mut vim = folded(old, method);
        // The file shown, read again and refused.
        typed(&mut vim, "G");
        let saved = vim.checkpoint_window();
        opens(&mut vim, 20, &new);
        vim.restore_window(saved).unwrap();
        assert!(vim.position().0 < new.lines().count(), "{method} {new:?}");
        typed(&mut vim, "ggj");
        assert_eq!(vim.position().0, line, "{method} {new:?}");
        assert_eq!(found(&mut vim, 1), folds, "{method} {new:?}");
        // The file out of view, refused and then opened.
        let mut vim = folded(old, method);
        opens(&mut vim, 21, "other\n");
        let saved = vim.checkpoint_window();
        opens(&mut vim, 20, &new);
        vim.restore_window(saved).unwrap();
        assert_eq!(vim.text(), "other\n");
        opens(&mut vim, 20, &new);
        assert_eq!(found(&mut vim, 1), folds, "{method} {new:?}");
    }
}

#[test]
fn a_window_that_came_back_to_a_file_keeps_one_view_of_it() {
    let start = |buffer, bytes| WindowStart {
        window: Rd(2),
        origin: None,
        buffer: Rd(buffer),
        source: None,
        bytes,
        rows: 10,
        line: 0,
    };
    let text = "a\nb\nc\n\td\n\te\nf\n";
    let mut vim = folded(text, "indent");
    typed(&mut vim, "G");
    vim.copy_window(Rd(1), Rd(2)).unwrap();
    vim.rebind_window(start(21, b"other\n")).unwrap();
    assert_eq!(vim.window_position(Rd(2)), Ok((0, 0)));
    vim.rebind_window(start(20, text.as_bytes())).unwrap();
    assert_eq!(vim.window_position(Rd(2)), Ok((5, 0)));
    // In the window itself, then from the other one.
    vim.activate_window(Rd(2)).unwrap();
    typed(&mut vim, "ggO<CR><CR><CR><CR><CR><Esc>");
    vim.activate_window(Rd(1)).unwrap();
    typed(&mut vim, "Gog<Esc>");
    vim.activate_window(Rd(2)).unwrap();
    for window in [1, 2] {
        assert_eq!(found(&mut vim, window), [(9, 2)], "{window}");
    }
}

#[test]
fn a_closed_indent_fold_counts_the_lines_taken_above_it() {
    let text = "a\nb\n\tc\n\td\ne\nf\n";
    // Typed in its window.
    let mut vim = folded(text, "indent");
    typed(&mut vim, "ggjddj");
    assert_eq!(vim.position().0, 3);
    // From outside, while another file is shown.
    let mut vim = folded(text, "indent");
    vim.copy_window(Rd(1), Rd(2)).unwrap();
    opens(&mut vim, 21, "other\n");
    vim.refresh_window(Rd(2), b"a\n\tc\n\td\ne\nf\n").unwrap();
    vim.activate_window(Rd(2)).unwrap();
    typed(&mut vim, "ggjj");
    assert_eq!(vim.position().0, 3);
}

#[test]
fn a_file_opened_again_has_its_view_unless_a_line_is_asked_for() {
    let mut vim = folded(INDENT, "indent");
    opens(&mut vim, 21, "other\n");
    vim.set("foldmethod=marker");
    opens(&mut vim, 20, INDENT);
    assert_eq!(vim.window_options(Rd(1)).unwrap().foldmethod, "indent");
    typed(&mut vim, "G");
    vim.leave();
    vim.opened(Rd(20), None, INDENT.as_bytes(), 10, 1, None);
    assert_eq!(vim.position().0, 0);
}

#[test]
fn a_new_file_has_none_of_the_folds_of_the_one_left() {
    let mut vim = folded(INDENT, "indent");
    opens(&mut vim, 21, "p\nq\nr\ns\n");
    assert_eq!(found(&mut vim, 1), []);
    typed(&mut vim, "ggj");
    assert_eq!(vim.position().0, 1);
}

#[test]
fn a_view_passed_over_for_a_line_is_not_kept() {
    let text = "a\nb\nc\n\td\n\te\nf\n";
    let mut vim = folded(text, "indent");
    typed(&mut vim, "G");
    vim.copy_window(Rd(1), Rd(2)).unwrap();
    opens(&mut vim, 21, "other\n");
    vim.leave();
    vim.opened(Rd(20), None, text.as_bytes(), 10, 1, None);
    typed(&mut vim, "ggO<CR><CR><CR><CR><CR><Esc>");
    vim.activate_window(Rd(2)).unwrap();
    typed(&mut vim, "Gog<Esc>gg3dd");
    for window in [1, 2] {
        assert_eq!(found(&mut vim, window), [(6, 2)], "{window}");
    }
}

const A: &str = "a1 one\n";
const B: &str = "b2 {{{\n  b3 in\nb4 }}}\n";
const C: &str = "c5 two\n";
const D: &str = "  d6 {{{\nd7 in\nd8 }}}\n";
const E: &str = "e9 end\n";
/// The lines of those folds where they stand at first.
const FOLDS: Lines = &[(2, 4), (6, 8)];

type Lines = &'static [(u64, u64)];

/// The line the keys are typed on, what they leave of the text, the
/// cursor's line and column, and the lines of the folds still closed.
type Row =
    (usize, &'static str, &'static [&'static str], (usize, usize), Lines);

/// Each row typed in `text`, its folds closed, as Neovim leaves it.
fn leaves(text: &[&str], rows: &[Row]) {
    for (line, keys, want, at, left) in rows {
        let mut vim = folded(&text.concat(), "marker");
        typed(&mut vim, &format!("gg{line}G{keys}"));
        assert_eq!(vim.text(), want.concat(), "{line} {keys}");
        let (row, column) = vim.position();
        assert_eq!((row + 1, column), *at, "{line} {keys}");
        assert_eq!(drawn(&vim), *left, "{line} {keys}");
    }
}

/// The lines of the folds closed in `vim`.
fn drawn(vim: &Vim) -> Vec<(u64, u64)> {
    let folds = closed(vim, 1);
    folds.iter().map(|v| (v.line + 1, v.line + v.lines)).collect()
}

#[test]
fn an_operator_takes_a_closed_fold_whole() {
    let rows: &[Row] = &[
        (2, "dd", &[A, C, D, E], (2, 0), &[(3, 5)]),
        (1, "2dd", &[C, D, E], (1, 0), &[(2, 4)]),
        (6, "dk", &[A, B, E], (5, 0), &[(2, 4)]),
        (5, "dj", &[A, B, E], (5, 0), &[(2, 4)]),
        (2, "x", &[A, C, D, E], (2, 0), &[(3, 5)]),
        (2, "D", &[A, C, D, E], (2, 0), &[(3, 5)]),
        (2, "diw", &[A, C, D, E], (2, 0), &[(3, 5)]),
        (2, "ccN<Esc>", &[A, "N\n", C, D, E], (2, 0), &[(4, 6)]),
        (2, "CN<Esc>", &[A, "N\n", C, D, E], (2, 0), &[(4, 6)]),
        (2, "gUU", &[A, "B2 {{{\n  B3 IN\nB4 }}}\n", C, D, E], (2, 0), FOLDS),
        // The line above the text's new end is a fold's first.
        (9, "dd", &[A, B, C, D], (6, 0), FOLDS),
        // Not the fold in whose first column a motion stops.
        (1, "jmakd`a", &[B, C, D, E], (1, 0), &[(1, 3), (5, 7)]),
        (2, "llmad`a", &[A, B, C, D, E], (2, 2), &[(6, 8)]),
        // Only text of a line: backwards, and at its end.
        (
            2,
            "lldh",
            &[A, "b {{{\n  b3 in\nb4 }}}\n", C, D, E],
            (2, 1),
            &[(6, 8)],
        ),
        (
            2,
            "lllllx",
            &[A, "b2 {{\n  b3 in\nb4 }}}\n", C, D, E],
            (2, 4),
            &[(6, 8)],
        ),
    ];
    leaves(&[A, B, C, D, E], rows);
    // Nothing is below the last fold.
    leaves(&[A, B], &[(2, "2dd", &[A, B], (2, 0), &[(2, 4)])]);
}

#[test]
fn a_word_motion_and_a_selection_take_a_closed_fold_whole() {
    let rows: &[Row] = &[
        (2, "dw", &[A, C, D, E], (2, 0), &[(3, 5)]),
        (1, "d3e", &[C, D, E], (1, 0), &[(2, 4)]),
        (5, "d2b", &["a1 \n", C, D, E], (1, 2), &[(3, 5)]),
        (2, "cwN<Esc>", &[A, "N\n", C, D, E], (2, 0), &[(4, 6)]),
        (2, "c2wN<Esc>", &[A, "N two\n", D, E], (2, 0), &[(3, 5)]),
        (1, "c3eN<Esc>", &["N\n", C, D, E], (1, 0), &[(3, 5)]),
        (2, "Vd", &[A, C, D, E], (2, 0), &[(3, 5)]),
        (2, "vd", &[A, C, D, E], (2, 0), &[(3, 5)]),
        (5, "Vkd", &[A, D, E], (2, 0), &[(2, 4)]),
        (5, "vkd", &[A, "5 two\n", D, E], (2, 0), &[(3, 5)]),
        (
            6,
            "VkU",
            &[A, B, "C5 TWO\n", "  D6 {{{\nD7 IN\nD8 }}}\n", E],
            (5, 0),
            FOLDS,
        ),
    ];
    leaves(&[A, B, C, D, E], rows);
    leaves(&[A, B], &[(2, "de", &[A], (1, 0), &[])]);
}

#[test]
fn lines_are_put_around_a_closed_fold_and_text_is_typed_in_an_open_one() {
    let rows: &[Row] = &[
        (2, "yyp", &[A, B, B, C, D, E], (5, 0), &[(2, 4), (5, 7), (9, 11)]),
        (1, "yyjp", &[A, B, A, C, D, E], (5, 0), &[(2, 4), (7, 9)]),
        (1, "yyjP", &[A, A, B, C, D, E], (2, 0), &[(3, 5), (7, 9)]),
        (2, "oN<Esc>", &[A, B, "N\n", C, D, E], (5, 0), &[(2, 4), (7, 9)]),
        (2, "ON<Esc>", &[A, "N\n", B, C, D, E], (2, 0), &[(3, 5), (7, 9)]),
        (2, "i", &[A, B, C, D, E], (2, 0), &[(6, 8)]),
        (2, "iN<Esc>", &[A, "N", B, C, D, E], (2, 0), &[(6, 8)]),
        (1, "ix<Down><Esc>", &["x", A, B, C, D, E], (2, 0), &[(6, 8)]),
        (
            1,
            "ix<Down>y",
            &["x", A, "by2", " {{{\n  b3 in\nb4 }}}\n", C, D, E],
            (2, 2),
            &[(6, 8)],
        ),
        (
            2,
            "rZ",
            &[A, "Z2 {{{\n  b3 in\nb4 }}}\n", C, D, E],
            (2, 0),
            &[(6, 8)],
        ),
        (
            2,
            ">>",
            &[A, "\tb2 {{{\n\t  b3 in\n\tb4 }}}\n", C, D, E],
            (2, 0),
            &[(6, 8)],
        ),
        (5, "V>", &[A, B, "\t", C, D, E], (5, 0), FOLDS),
        // As deep as the fold's last line below it, as its first above.
        (6, "oN<Esc>", &[A, B, C, D, "N\n", E], (9, 0), FOLDS),
        (6, "ON<Esc>", &[A, B, C, "  N\n", D, E], (6, 2), &[(2, 4), (7, 9)]),
        // Closing a fold keeps the column the cursor wants, `zM` does not.
        (2, "lllzcj", &[A, B, C, D, E], (5, 3), FOLDS),
        (2, "lllzMj", &[A, B, C, D, E], (5, 0), FOLDS),
        (2, "$zMj", &[A, B, C, D, E], (5, 5), FOLDS),
    ];
    leaves(&[A, B, C, D, E], rows);
}

/// A last line with no newline ends its fold too, so a selection leaves
/// that fold again. What stays of the last line keeps its end.
#[test]
fn a_selection_leaves_a_closed_fold_at_the_end_of_the_text() {
    const FOLD: &str = "c3 {{{\nc4 in\nc5 }}}";
    let folds: Lines = &[(3, 5)];
    let rows: &[Row] = &[
        (1, "VGkd", &[FOLD], (1, 0), &[(1, 3)]),
        (1, "vGkd", &["2 two\n", FOLD], (1, 0), &[(2, 4)]),
        (1, "vjjkkd", &["1 one\nb2 two\n", FOLD], (1, 0), folds),
        (1, "vGbd", &["wo\n", FOLD], (1, 0), &[(2, 4)]),
        (1, "VGk>", &["\ta1 one\n\tb2 two\n", FOLD], (1, 0), folds),
        (1, "vGk>", &["\ta1 one\n\tb2 two\n", FOLD], (1, 0), folds),
        (5, "Vkd", &["a1 one"], (1, 0), &[]),
        (5, "Vkkd", &[""], (1, 0), &[]),
        (5, "VkkjU", &["a1 one\nB2 TWO\nC3 {{{\nC4 IN\nC5 }}}"], (2, 0), folds),
        (5, "VkjU", &["a1 one\nb2 two\nC3 {{{\nC4 IN\nC5 }}}"], (3, 0), folds),
        (5, "VkoU", &["a1 one\nB2 TWO\nC3 {{{\nC4 IN\nC5 }}}"], (2, 0), folds),
        (5, "vkU", &["a1 one\nB2 TWO\nC3 {{{\nC4 IN\nC5 }}}"], (2, 0), folds),
        (
            5,
            "A<Up>z<Esc>",
            &["a1 one\nb2 two\nc3 {{{\nc4 inz\nc5 }}}"],
            (4, 5),
            &[],
        ),
    ];
    for end in ["", "\n"] {
        let text = ["a1 one\nb2 two\n", FOLD, end].concat();
        for (line, keys, want, at, left) in rows {
            let mut vim = folded(&text, "marker");
            typed(&mut vim, &format!("gg{line}G{keys}"));
            let shown = vim.text().trim_end_matches('\n');
            assert_eq!(shown, want.concat(), "{line} {keys} {end:?}");
            let (row, column) = vim.position();
            assert_eq!((row + 1, column), *at, "{line} {keys} {end:?}");
            assert_eq!(drawn(&vim), *left, "{line} {keys} {end:?}");
        }
        // The line above the last one is a fold's first.
        let mut vim = folded(&["b1 {{{\nb2 }}}\nc3 q", end].concat(), "marker");
        typed(&mut vim, "Gdd");
        assert_eq!(vim.position(), (0, 0), "{end:?}");
    }
}

/// The line comes in below the fold, and the cursor was on the fold.
#[test]
fn undoing_a_line_opened_after_a_closed_fold_goes_back_to_the_fold() {
    let text = [A, B, C, D, E].concat();
    for keys in ["ggjoN<Esc>u", "ggjyypu"] {
        let mut vim = folded(&text, "marker");
        assert_eq!(typed(&mut vim, keys), reovim_plugin_vim::Effect::Undo);
        vim.loaded(text.as_bytes());
        assert_eq!(vim.position(), (1, 0), "{keys}");
    }
}

/// The character a word ends in is the first word of the count.
#[test]
fn a_counted_change_of_words_from_a_words_last_character() {
    for (keys, want) in [
        ("c2wN<Esc>", "N cc dd\n"),
        ("c3wN<Esc>", "N dd\n"),
        ("wlc2wN<Esc>", "a bN dd\n"),
    ] {
        let mut vim = vim("a bb cc dd\n");
        typed(&mut vim, keys);
        assert_eq!(vim.text(), want, "{keys}");
    }
}

/// An open fold stays open while its first line's indent is typed in.
#[test]
fn an_open_indent_fold_stays_open_as_its_first_line_changes() {
    for keys in ["Ix<Esc>", ">>", "gUU"] {
        let mut vim = folded(INDENT, "indent");
        let line = found(&mut vim, 1)[0].0;
        typed(&mut vim, &format!("zMgg{}Gzo{keys}", line + 1));
        let open = found(&mut vim, 1).iter().all(|fold| fold.0 != line);
        assert!(open, "{keys}");
    }
}

type AfterEdit<'a> = (&'a str, &'a str, &'a [(u64, u64)]);

/// A fold that was there keeps its state, however deep an edit puts it, and
/// a new one inside an open fold is open. After `zR` all these closed, and
/// the next `dd` took a whole fold.
#[test]
fn an_edit_closes_no_fold_that_is_open() {
    let three = "a {{{\nb\nc }}}\nd {{{\ne\nf }}}\ng {{{\nh\ni }}}\nj\n";
    let cases: &[AfterEdit<'_>] = &[
        // Two folds sink one level into the first, and `u` lifts them.
        ("zR", "3G0dd", &[]),
        ("zR", "3G0ddu", &[]),
        ("zR", "3G$x", &[]),
        // One closed by hand stays closed, and the other open.
        ("zR7Gzc", "3G0dd", &[(6, 8)]),
        ("zMzo4Gzo", "3G0dd", &[(6, 8)]),
        // New ones: in an open fold, around closed ones, on their own. One
        // that is typed is open, one put follows the level.
        ("zR", "4G0yyp", &[]),
        ("zM", "Oq {{{<Esc>", &[(2, 4), (5, 7), (8, 10)]),
        ("zR", "Oq {{{<Esc>", &[]),
        ("zM", "yyP", &[(1, 3), (4, 6), (7, 9), (10, 12)]),
    ];
    for &(folds, edit, shut) in cases {
        let mut vim = vim(three);
        typed(&mut vim, folds);
        typed(&mut vim, edit);
        assert_eq!(visible(&vim), shut, "{folds} {edit}");
    }
    // A new fold in a new one, both over lines in sight.
    let mut heads = vim("a {{{\nb\nc\nd\ne }}}\nf\n");
    typed(&mut heads, "zMzo:2,3s/$/ {{{/<CR>");
    assert_eq!(visible(&heads), []);
    let nested = "a {{{\nb {{{\nc\nd }}}\ne }}}\nf {{{\ng\nh }}}\n";
    let mut nested = vim(nested);
    typed(&mut nested, "zR5yyGkp");
    assert_eq!(visible(&nested), []);
    let mut vim = vim(three);
    typed(&mut vim, "zR3G0dddd");
    assert_eq!(vim.text(), three.replace("c }}}\nd {{{\n", ""));
}
