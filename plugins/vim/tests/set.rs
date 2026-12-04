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
    for (name, default, new) in
        [("signcolumn", "auto", "yes"), ("scrolloff", "0", "3")]
    {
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
    let opening = vim.opening_options(Rd(1)).unwrap();
    let word = parse("nowrap").unwrap().unwrap();
    vim.preview_option(Rd(1), word).unwrap().unwrap();
    vim.restore_options(opening);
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
