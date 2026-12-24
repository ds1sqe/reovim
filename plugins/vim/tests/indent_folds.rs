//! Actual-whitespace folds, retained edits and bounded source walking.
mod common;
use common::{Vim, typed};
use reovim_kernel_interface::{Error, Rd};
use reovim_plugin_vim::FoldStep;
use std::{fmt::Write, time::Instant};

fn scene(text: &str, sw: u64, ts: u64) -> Vim {
    let mut vim = Vim::default();
    vim.opened(Rd(20), None, text.as_bytes(), 10, 0, None);
    vim.bind_window(Rd(1)).unwrap();
    vim.set(&format!("sw={sw} ts={ts} fdm=indent"));
    vim
}

fn settle(vim: &mut Vim) -> Vec<FoldStep> {
    let mut steps = Vec::new();
    for _ in 0..4096 {
        let step = vim.advance_folds(Rd(1)).unwrap();
        assert!(step.units <= 4096);
        assert!(step.bytes <= 64 * 1024);
        assert!(step.queries <= 128);
        steps.push(step);
        if !step.pending {
            return steps;
        }
    }
    panic!("fold preparation did not finish");
}

fn visible(vim: &Vim) -> Vec<(u64, u64)> {
    let folds = vim.window_folds(Rd(1)).unwrap().1;
    folds
        .iter()
        .filter(|v| {
            !folds.iter().any(|parent| {
                parent != *v && parent.from <= v.from && parent.to >= v.to
            })
        })
        .map(|v| (v.line + 1, v.line + v.lines))
        .collect()
}

#[test]
fn indentation_matches_captured_nvim_levels_tabs_blanks_and_ignored_lines() {
    let fixtures: &[(&str, &str)] = &[
        (
            "nested",
            concat!(
                "root\n",
                "  two\n",
                "    four\n",
                "      six\n",
                "    four-after\n",
                "  two-after\n",
                "root2\n",
            ),
        ),
        (
            "tabs",
            "root\n\tone\n\t  mixed\n \talign\n\t\tdeep\n    spaces\nroot2\n",
        ),
        ("blanks", "\nroot\n\n  one\n\n    two\n\n  one-after\n\nroot2\n\n\n"),
        (
            "ignore",
            concat!(
                "# lead\n",
                "root\n",
                "  one\n",
                "    two\n",
                "      # comment\n",
                "# no indent\n",
                "  # parent\n",
                "    two-again\n",
                "  one-after\n",
                "# between\n",
                "root2\n",
                "# tail\n",
            ),
        ),
        ("only-ignore", "  # one\n\n    # two\n\n"),
        (
            "deep-jump",
            concat!(
                "root\n",
                "        eight\n",
                "                sixteen\n",
                "                again\n",
                "        eight-again\n",
                "root2\n",
            ),
        ),
    ];
    for &(name, text) in fixtures {
        for (sw, ts) in [(2, 4), (2, 8), (4, 4), (4, 8)] {
            check_fixture(name, text, sw, ts);
        }
    }
}

fn check_fixture(name: &str, text: &str, sw: u64, ts: u64) {
    let mut vim = scene(text, sw, ts);
    settle(&mut vim);
    for level in [0, 1, 99] {
        vim.set(&format!("foldlevel={level}"));
        let expected = expected(name, sw, ts, level);
        assert_eq!(visible(&vim), expected, "{name} sw{sw} ts{ts} fdl{level}");
        assert_eq!(vim.text(), text);
    }
}

type Reference<'a> = (&'a str, u64, u64, u64, &'a [(u64, u64)]);

// Nvim 0.12.6 observations, with single-line folds normalized away.
const REFERENCE: &[Reference<'_>] = &[
    ("nested", 2, 4, 0, &[(2, 6)]),
    ("nested", 2, 4, 1, &[(3, 5)]),
    ("nested", 2, 4, 99, &[]),
    ("nested", 2, 8, 0, &[(2, 6)]),
    ("nested", 2, 8, 1, &[(3, 5)]),
    ("nested", 2, 8, 99, &[]),
    ("nested", 4, 4, 0, &[(3, 5)]),
    ("nested", 4, 4, 1, &[]),
    ("nested", 4, 4, 99, &[]),
    ("nested", 4, 8, 0, &[(3, 5)]),
    ("nested", 4, 8, 1, &[]),
    ("nested", 4, 8, 99, &[]),
    ("tabs", 2, 4, 0, &[(2, 6)]),
    ("tabs", 2, 4, 1, &[(2, 6)]),
    ("tabs", 2, 4, 99, &[]),
    ("tabs", 2, 8, 0, &[(2, 6)]),
    ("tabs", 2, 8, 1, &[(2, 6)]),
    ("tabs", 2, 8, 99, &[]),
    ("tabs", 4, 4, 0, &[(2, 6)]),
    ("tabs", 4, 4, 1, &[]),
    ("tabs", 4, 4, 99, &[]),
    ("tabs", 4, 8, 0, &[(2, 6)]),
    ("tabs", 4, 8, 1, &[(2, 5)]),
    ("tabs", 4, 8, 99, &[]),
    ("blanks", 2, 4, 0, &[(4, 8)]),
    ("blanks", 2, 4, 1, &[]),
    ("blanks", 2, 4, 99, &[]),
    ("blanks", 2, 8, 0, &[(4, 8)]),
    ("blanks", 2, 8, 1, &[]),
    ("blanks", 2, 8, 99, &[]),
    ("blanks", 4, 4, 0, &[]),
    ("blanks", 4, 4, 1, &[]),
    ("blanks", 4, 4, 99, &[]),
    ("blanks", 4, 8, 0, &[]),
    ("blanks", 4, 8, 1, &[]),
    ("blanks", 4, 8, 99, &[]),
    ("ignore", 2, 4, 0, &[(3, 9)]),
    ("ignore", 2, 4, 1, &[(4, 8)]),
    ("ignore", 2, 4, 99, &[]),
    ("ignore", 2, 8, 0, &[(3, 9)]),
    ("ignore", 2, 8, 1, &[(4, 8)]),
    ("ignore", 2, 8, 99, &[]),
    ("ignore", 4, 4, 0, &[(4, 8)]),
    ("ignore", 4, 4, 1, &[]),
    ("ignore", 4, 4, 99, &[]),
    ("ignore", 4, 8, 0, &[(4, 8)]),
    ("ignore", 4, 8, 1, &[]),
    ("ignore", 4, 8, 99, &[]),
    ("only-ignore", 2, 4, 0, &[]),
    ("only-ignore", 2, 4, 1, &[]),
    ("only-ignore", 2, 4, 99, &[]),
    ("only-ignore", 2, 8, 0, &[]),
    ("only-ignore", 2, 8, 1, &[]),
    ("only-ignore", 2, 8, 99, &[]),
    ("only-ignore", 4, 4, 0, &[]),
    ("only-ignore", 4, 4, 1, &[]),
    ("only-ignore", 4, 4, 99, &[]),
    ("only-ignore", 4, 8, 0, &[]),
    ("only-ignore", 4, 8, 1, &[]),
    ("only-ignore", 4, 8, 99, &[]),
    ("deep-jump", 2, 4, 0, &[(2, 5)]),
    ("deep-jump", 2, 4, 1, &[(2, 5)]),
    ("deep-jump", 2, 4, 99, &[]),
    ("deep-jump", 2, 8, 0, &[(2, 5)]),
    ("deep-jump", 2, 8, 1, &[(2, 5)]),
    ("deep-jump", 2, 8, 99, &[]),
    ("deep-jump", 4, 4, 0, &[(2, 5)]),
    ("deep-jump", 4, 4, 1, &[(2, 5)]),
    ("deep-jump", 4, 4, 99, &[]),
    ("deep-jump", 4, 8, 0, &[(2, 5)]),
    ("deep-jump", 4, 8, 1, &[(2, 5)]),
    ("deep-jump", 4, 8, 99, &[]),
];

fn expected(name: &str, sw: u64, ts: u64, level: u64) -> Vec<(u64, u64)> {
    REFERENCE
        .iter()
        .find(|v| (v.0, v.1, v.2, v.3) == (name, sw, ts, level))
        .expect("captured reference")
        .4
        .to_vec()
}

#[test]
fn a_one_line_edit_uses_the_cached_index_in_a_hundred_thousand_line_buffer() {
    let chunk = format!("root\n  head\n{}", "  body\n".repeat(48));
    let source = chunk.repeat(2000);
    let mut vim = scene(&source, 2, 4);
    settle(&mut vim);
    let at = source.len() / 2 + "root\n  head\n".len();
    vim.ran(|vim| vim.replace(at, 0, "  ".into()));
    let start = Instant::now();
    let steps = settle(&mut vim);
    let bytes: usize = steps.iter().map(|v| v.bytes).sum();
    assert!(bytes <= "    body\n".len());
    println!(
        concat!(concat!(
            "indent100k turns={} max_units={} max_bytes={} ",
            "max_queries={} walk_us={}"
        ),),
        steps.len(),
        steps.iter().map(|v| v.units).max().unwrap(),
        steps.iter().map(|v| v.bytes).max().unwrap(),
        steps.iter().map(|v| v.queries).max().unwrap(),
        start.elapsed().as_micros()
    );
    typed(&mut vim, "zM");
    let folds = vim.window_folds(Rd(1)).unwrap().1;
    assert_eq!(folds[0].line, 1);
    assert_eq!(folds.last().unwrap().line, 99_951);
}

#[test]
fn edits_reconcile_closed_headers_and_restoring_text_does_not_restore_closure()
{
    let source = "root\n  head\n  body\nend\n";
    let mut vim = scene(source, 2, 4);
    settle(&mut vim);
    typed(&mut vim, "jzc");
    let header = source.find("head").unwrap();
    vim.ran(|vim| vim.replace(header, "head".len(), "other".into()));
    assert_eq!(
        vim.fold_candidates(Rd(1), 0, vim.text().len() as u64),
        Err(Error::Busy)
    );
    assert_eq!(visible(&vim), []);
    settle(&mut vim);
    assert_eq!(visible(&vim), []);
    vim.loaded(source.as_bytes());
    settle(&mut vim);
    assert_eq!(visible(&vim), []);
    assert_eq!(vim.text(), source);
}

#[test]
fn source_options_cancel_work_and_oversized_indexes_report_once() {
    let mut vim = scene("root\n  # one\n  two\nend\n", 2, 4);
    assert!(vim.folds_pending(Rd(1)).unwrap());
    vim.cancel_folds(Rd(1)).unwrap();
    assert_eq!(vim.advance_folds(Rd(1)).unwrap().units, 0);
    settle(&mut vim);
    vim.set("fdi= fdl=0");
    settle(&mut vim);
    assert_eq!(visible(&vim), [(2, 3)]);
    vim.set("fdm=unknown");
    assert_eq!(vim.view_options().foldmethod, "indent");
    vim.set("fdm?");
    assert!(vim.notice().2.contains("foldmethod: indent"));
    vim.set("fdi& fdm&");
    assert_eq!(vim.view_options().foldmethod, "marker");
    assert_eq!(vim.view_options().foldignore, "#");
    assert!(!vim.folds_pending(Rd(1)).unwrap());
    let source = "line\n".repeat(262_145);
    let mut large = scene(&source, 2, 4);
    let steps = settle(&mut large);
    assert!(steps.last().unwrap().disabled);
    assert_eq!(large.notice().2, "file too large for indent folds");
    let notice = large.notice().0;
    assert_eq!(visible(&large), []);
    large.advance_folds(Rd(1)).unwrap();
    assert_eq!(large.notice().0, notice);
    assert_eq!(large.text(), source);
}

#[test]
fn indent_depth_uses_nvim_default_twenty_and_refuses_candidate_overflow() {
    let mut source = String::from("root\n");
    for level in 1..=25 {
        writeln!(
            source,
            "{}head\n{}body",
            "  ".repeat(level),
            "  ".repeat(level)
        )
        .unwrap();
    }
    source.push_str("end\n");
    let mut deep = scene(&source, 2, 4);
    settle(&mut deep);
    let found = deep.fold_candidates(Rd(1), 0, source.len() as u64).unwrap();
    assert_eq!(found.iter().map(|v| v.level).max(), Some(20));
    let source = "root\n  one\n  two\n".repeat(4097);
    let mut over = scene(&source, 2, 4);
    settle(&mut over);
    assert_eq!(visible(&over), []);
    typed(&mut over, "zc");
    assert!(over.notice().2.contains("indent fold limit exceeded"));
    assert_eq!(over.text(), source);
}

#[test]
fn incremental_ranges_match_fresh_source_after_line_and_ignored_run_edits() {
    let source = "root\n  alpha\n    inner\n    body\n  omega\nend\n";
    let mut vim = scene(source, 2, 4);
    settle(&mut vim);
    for (target, len, replacement) in [
        ("    inner", 2, ""),
        ("  alpha", 0, "\n"),
        ("    body", 0, "# ignored\n"),
        ("  omega\n", 8, ""),
        ("end\n", 0, "  새\n"),
        ("root\n", 5, ""),
        ("  alpha\n", 8, "  alpha\n  add\n"),
    ] {
        let at = vim.text().find(target).unwrap();
        vim.ran(|vim| vim.replace(at, len, replacement.into()));
        settle(&mut vim);
        let mut fresh = scene(vim.text(), 2, 4);
        settle(&mut fresh);
        let end = vim.text().len() as u64;
        assert_eq!(
            vim.fold_candidates(Rd(1), 0, end),
            fresh.fold_candidates(Rd(1), 0, end),
            "{target:?}"
        );
    }
}

#[test]
fn a_long_indent_line_slices_bytes_and_zero_shiftwidth_uses_tabstop() {
    let source = format!("{}head\n  body\nend\n", " ".repeat(70 * 1024));
    let mut vim = scene(&source, 2, 256);
    let steps = settle(&mut vim);
    assert_eq!(steps.iter().map(|v| v.bytes).max(), Some(64 * 1024));
    assert_eq!(vim.text(), source);
    let mut zero = scene("root\n\tone\n\ttwo\nend\n", 0, 4);
    settle(&mut zero);
    typed(&mut zero, "zM");
    assert_eq!(visible(&zero), [(2, 3)]);
}

#[test]
fn indent_anchors_survive_but_destroyed_ranges_do_not_reclose_after_restore() {
    let source = "root\n  head\n  body\nend\n";
    let mut vim = scene(source, 2, 4);
    settle(&mut vim);
    typed(&mut vim, "jzc");
    vim.ran(|vim| vim.replace(5, 0, "  ".into()));
    settle(&mut vim);
    assert_eq!(visible(&vim), [(2, 3)]);
    let body = vim.text().find("  body").unwrap();
    vim.ran(|vim| vim.replace(body, 2, String::new()));
    settle(&mut vim);
    assert_eq!(visible(&vim), []);
    vim.loaded(source.as_bytes());
    settle(&mut vim);
    assert_eq!(visible(&vim), []);
    assert_eq!(vim.text(), source);
}

#[test]
fn repeated_local_indent_and_newline_changes_keep_the_cold_range_relations() {
    let source = concat!(
        "root\n  a\n    b\n\n  # ignored\n  c\nend\n",
        "root2\n\td\n\t  e\n\tf\nend2\n"
    );
    let mut vim = scene(source, 2, 4);
    settle(&mut vim);
    let mut seed = 17u64;
    for turn in 0..100 {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        let lines: Vec<_> = vim.text().split_inclusive('\n').collect();
        let line = usize::try_from(seed % lines.len() as u64).unwrap();
        let from: usize = lines[..line].iter().map(|v| v.len()).sum();
        let len = lines[line].len()
            - lines[line].trim_start_matches([' ', '\t']).len();
        let indent = ["", "  ", "    ", "\t", "      "][turn % 5];
        let indent =
            if turn % 10 == 0 { format!("\n{indent}") } else { indent.into() };
        vim.ran(|vim| vim.replace(from, len, indent));
        settle(&mut vim);
        let mut fresh = scene(vim.text(), 2, 4);
        settle(&mut fresh);
        let end = vim.text().len() as u64;
        assert_eq!(
            vim.fold_candidates(Rd(1), 0, end),
            fresh.fold_candidates(Rd(1), 0, end),
            "turn {turn}"
        );
    }
}

#[test]
fn same_header_ranges_keep_their_closed_identity_when_levels_shift() {
    let source = "root\n    head\n    inner\n  body\n  tail\nend\n";
    let mut vim = scene(source, 2, 4);
    settle(&mut vim);
    typed(&mut vim, "jzc");
    assert_eq!(visible(&vim), [(2, 3)]);
    let mut from = 0;
    let mut starts = Vec::new();
    for (line, text) in source.split_inclusive('\n').enumerate() {
        if (1..=4).contains(&line) {
            starts.push(from);
        }
        from += text.len();
    }
    for at in starts.into_iter().rev() {
        vim.ran(|vim| vim.replace(at, 0, "  ".into()));
    }
    settle(&mut vim);
    assert_eq!(visible(&vim), [(2, 3)]);
    let folds = vim.fold_candidates(Rd(1), 0, vim.text().len() as u64).unwrap();
    assert_eq!(
        folds.iter().filter(|v| v.closed).map(|v| v.level).collect::<Vec<_>>(),
        [3]
    );
}

#[test]
fn passive_buffer_rebinding_restores_the_options_that_own_its_fold_cache() {
    let source = "root {{{\n  head\n  body\nend }}}\n";
    let mut vim = scene(source, 2, 4);
    settle(&mut vim);
    vim.set("fdl=0 fdc=2");
    vim.copy_window(Rd(1), Rd(2)).unwrap();
    vim.rebind_window(reovim_plugin_vim::windows::WindowStart {
        window: Rd(2),
        origin: None,
        buffer: Rd(21),
        source: None,
        bytes: b"other {{{\ninside\nend }}}\n",
        rows: 10,
        line: 0,
    })
    .unwrap();
    vim.activate_window(Rd(2)).unwrap();
    vim.set("fdm=marker ts=8 sw=8 fdc=0 fdl=99");
    vim.activate_window(Rd(1)).unwrap();
    vim.rebind_window(reovim_plugin_vim::windows::WindowStart {
        window: Rd(2),
        origin: None,
        buffer: Rd(20),
        source: None,
        bytes: source.as_bytes(),
        rows: 10,
        line: 0,
    })
    .unwrap();
    let values = vim.window_options(Rd(2)).unwrap();
    assert_eq!(values.foldmethod, "indent");
    assert_eq!(values.tabstop, 4);
    assert_eq!(values.shiftwidth, 2);
    assert_eq!(values.foldlevel, 0);
    assert_eq!(values.foldcolumn, 2);
    assert_eq!(vim.window_folds(Rd(2)).unwrap().1[0].line, 1);
}

/// `>j` begins a fold inside one that is open: its lines stay in sight, as
/// in Neovim.
#[test]
fn a_new_fold_inside_an_open_one_is_open() {
    let mut vim = scene("root\n  a\n  b\n  c\nend\n", 2, 8);
    settle(&mut vim);
    typed(&mut vim, "zMjzoj>j");
    settle(&mut vim);
    assert_eq!(vim.text(), "root\n  a\n    b\n    c\nend\n");
    assert_eq!(visible(&vim), []);
    typed(&mut vim, "zc");
    assert_eq!(visible(&vim), [(3, 4)]);
}

/// What is left of an open fold, or grows out of single lines, is open:
/// its lines were in sight, and the next `dd` takes one of them.
#[test]
fn an_edit_takes_no_line_out_of_sight() {
    let four = "fn a\n\tone\n\ttwo\n\tthree\n\tfour\nend\n";
    let single = "top\n\tone\nmid\n\ttwo\nend\n";
    let nested = "root\n\ta\n\tb\n\tc\n\td\nend\n";
    for (text, folds, edit, left) in [
        (four, "zMjzo", "dd", "fn a\n\tthree\n\tfour\nend\n"),
        (four, "zMjzoj", "0x", "fn a\n\tone\n\tthree\n\tfour\nend\n"),
        (four, "zMjzo", "<lt><lt>", "fn a\n\ttwo\n\tthree\n\tfour\nend\n"),
        (single, "zRjj", "dd", "top\n\tone\nend\n"),
        // The outer of the two new folds is as new as the inner.
        (nested, "zMjzoj", ">2jj>j", "root\n\ta\n\t\tb\n\t\t\td\nend\n"),
    ] {
        let mut vim = scene(text, 8, 8);
        settle(&mut vim);
        typed(&mut vim, folds);
        typed(&mut vim, edit);
        settle(&mut vim);
        assert_eq!(visible(&vim), [], "{folds} {edit}");
        typed(&mut vim, "dd");
        assert_eq!(vim.text(), left, "{folds} {edit} dd");
    }
}

/// While the line between them is empty the closed fold above and the open
/// one below are one, as closed as the upper. The next letter parts them.
#[test]
fn a_line_written_anew_leaves_the_open_fold_below_it_open() {
    let text = "a\n\tone\n\ttwo\nb\n\tsix\n\tten\nend\n";
    for key in ["cc", "S", "C"] {
        let mut vim = scene(text, 8, 8);
        settle(&mut vim);
        typed(&mut vim, "zMjjjzok");
        assert_eq!(visible(&vim), [(2, 3)], "{key}");
        for keys in [key, "n", "o", "<Esc>"] {
            typed(&mut vim, keys);
            settle(&mut vim);
        }
        assert_eq!(visible(&vim), [], "{key}");
        typed(&mut vim, "jdd");
        let left = "a\n\tone\n\ttwo\nno\n\tten\nend\n";
        assert_eq!(vim.text(), left, "{key}");
    }
}

/// The folds an edit puts are new, and follow the level.
#[test]
fn lines_put_beside_an_open_fold_are_folded_by_the_level() {
    let mut vim = scene("top\n\tone\n\ttwo\nend\n", 8, 8);
    settle(&mut vim);
    typed(&mut vim, "zMjyyGp");
    settle(&mut vim);
    assert_eq!(visible(&vim), [(2, 3), (5, 6)]);
}
