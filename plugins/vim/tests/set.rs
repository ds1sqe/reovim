//! The same option word describes a change, a query or a reset.

use reovim_plugin_vim::Vim;

#[test]
fn boolean_forms_share_the_value_and_feedback() {
    let mut vim = Vim::default();
    for (word, expected) in [
        ("wrap", "wrap: on"),
        ("wrap", "wrap: already on"),
        ("wrap?", "wrap: on"),
        ("wrap!", "wrap: off"),
        ("invwrap", "wrap: on"),
        ("nowrap", "wrap: off"),
        ("wrap&", "wrap: already off"),
        ("nu wrap", "number: on, wrap: on"),
        ("syntax=rust", "E474: Invalid argument: syntax=rust"),
        ("invcolorscheme", "E474: Invalid argument: invcolorscheme"),
        ("nocolorscheme", "E474: Invalid argument: nocolorscheme"),
        ("wrap=1", "E474: Invalid argument: wrap=1"),
    ] {
        vim.set(word);
        assert_eq!(vim.said(), expected, "{word}");
    }
}

#[test]
fn choices_and_numbers_query_assign_and_reset() {
    for (name, default, new) in [
        ("signcolumn", "auto", "yes"),
        ("scrolloff", "0", "3"),
        ("timeoutlen", "1000", "0"),
        ("sidescrolloff", "8", "0"),
    ] {
        let mut vim = Vim::default();
        for (word, value) in [
            (name.into(), default),
            (format!("{name}={new}"), new),
            (format!("{name}?"), new),
            (format!("{name}&"), default),
        ] {
            vim.set(&word);
            assert_eq!(vim.said(), format!("{name}: {value}"));
        }
        for word in [
            format!("no{name}"),
            format!("{name}!"),
            format!("inv{name}"),
            format!("{name}=bad"),
        ] {
            vim.set(&word);
            assert_eq!(vim.said(), format!("E474: Invalid argument: {word}"));
        }
    }
}

#[test]
fn cancelling_a_preview_preserves_independent_window_defaults() {
    use reovim_kernel_interface::Rd;
    use reovim_plugin_vim::options::parse;
    use reovim_plugin_vim::windows::WindowStart;

    let mut vim = Vim::default();
    vim.opened(Rd(11), None, b"source\n", 20, 0, None);
    vim.bind_window(Rd(1)).unwrap();
    vim.copy_window(Rd(1), Rd(2)).unwrap();
    vim.activate_window(Rd(2)).unwrap();
    vim.set("wrap");
    let word = parse("nowrap").unwrap().unwrap();
    let opening = vim.opening_option(Rd(1), word.spec).unwrap();
    vim.preview_option(Rd(1), word).unwrap().unwrap();
    let written = vim.opening_option(Rd(1), word.spec).unwrap();
    vim.restore_option(opening, written);
    vim.prepare_window(WindowStart {
        window: Rd(3),
        origin: None,
        buffer: Rd(12),
        source: None,
        bytes: b"new\n",
        rows: 20,
        line: 0,
    })
    .unwrap();
    assert!(!vim.window_options(Rd(1)).unwrap().wrap);
    assert!(vim.window_options(Rd(2)).unwrap().wrap);
    assert!(vim.window_options(Rd(3)).unwrap().wrap);
}

#[test]
fn a_newer_default_survives_while_the_previewed_window_rolls_back() {
    use reovim_kernel_interface::Rd;
    use reovim_plugin_vim::{options::parse, windows::WindowStart};
    let mut vim = Vim::default();
    vim.opened(Rd(11), None, b"one\n", 20, 0, None);
    vim.bind_window(Rd(1)).unwrap();
    vim.copy_window(Rd(1), Rd(2)).unwrap();
    let word = parse("so=5").unwrap().unwrap();
    let opening = vim.opening_option(Rd(1), word.spec).unwrap();
    vim.preview_option(Rd(1), word).unwrap().unwrap();
    let written = vim.opening_option(Rd(1), word.spec).unwrap();
    vim.activate_window(Rd(2)).unwrap();
    vim.set("so=3");
    vim.restore_option(opening, written);
    vim.prepare_window(WindowStart {
        window: Rd(3),
        origin: None,
        buffer: Rd(12),
        source: None,
        bytes: b"new\n",
        rows: 20,
        line: 0,
    })
    .unwrap();
    assert_eq!(vim.window_options(Rd(1)).unwrap().scrolloff, 0);
    assert_eq!(vim.window_options(Rd(3)).unwrap().scrolloff, 3);
}

#[test]
fn prose_overrides_survive_splits_and_cancelled_previews() {
    use reovim_kernel_interface::Rd;
    use reovim_plugin_vim::options::parse;

    let mut vim = Vim::default();
    let window = Rd(1);
    vim.bind_window(window).unwrap();
    vim.window_prose(window, true).unwrap();
    vim.init_option(parse("nowrap").unwrap().unwrap()).unwrap();
    assert!(vim.view_options().wrap);

    let word = parse("nowrap").unwrap().unwrap();
    let before = vim.opening_option(window, word.spec).unwrap();
    vim.preview_option(window, word).unwrap().unwrap();
    let written = vim.opening_option(window, word.spec).unwrap();
    vim.restore_option(before, written);
    vim.window_prose(window, false).unwrap();
    assert!(!vim.view_options().wrap);
    vim.window_prose(window, true).unwrap();
    assert!(vim.view_options().wrap);

    vim.set("wrap! nolinebreak");
    vim.copy_window(window, Rd(2)).unwrap();
    vim.window_prose(Rd(2), true).unwrap();
    let split = vim.window_options(Rd(2)).unwrap();
    assert!(!split.wrap && !split.break_words);
}

#[test]
fn continuation_mark_accepts_one_cell_or_empty() {
    let mut vim = Vim::default();
    vim.set("sbr=: bri!");
    assert_eq!(vim.view_options().continuation_mark, ":");
    assert!(!vim.view_options().align_continuations);
    for invalid in ["showbreak=xy", "sbr=界", "sbr=\u{7}"] {
        vim.set(invalid);
        assert!(vim.said().starts_with("E474:"));
        assert_eq!(vim.view_options().continuation_mark, ":");
    }
    vim.set("showbreak=");
    assert_eq!(vim.view_options().continuation_mark, "");
    vim.set("showbreak&");
    assert_eq!(vim.view_options().continuation_mark, "↪");
}
