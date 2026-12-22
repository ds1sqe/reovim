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
    assert_eq!(vim.window_folds(Rd(1)), Err(Error::NoSpace));
    assert_eq!(vim.fold_candidates(Rd(1), 0, 10), Err(Error::NoSpace));
    assert_eq!(vim.text(), source);
    assert!(vim.notice().2.contains("marker fold limit exceeded"));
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
        ("zMGi\u{e9}<Up>", 1),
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
