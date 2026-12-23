//! Work left for a later frame, and what ends it before its last line.

mod common;

use common::{Vim, typed};
use reovim_kernel_interface::Rd;
use reovim_plugin_vim::{Effect, Pause};

/// Two windows on one text, a `:g` that has marked its lines, and the
/// first line of its `:s` done.
fn midway() -> Vim {
    let mut vim = Vim::default();
    vim.opened(Rd(20), None, b"a\nb\na\n", 3, 0, None);
    vim.bind_window(Rd(1)).unwrap();
    vim.copy_window(Rd(1), Rd(2)).unwrap();
    assert!(vim.picked((0, 2), "/a/s/a/x/", false));
    vim.substitution((0, 2), "a/x/").unwrap();
    assert!(!vim.work(&mut || false), "one line, and more to do");
    vim
}

type Leave = fn(&mut Vim);

/// What a person or another caller may do meanwhile.
const LEAVING: [(&str, Leave); 4] = [
    ("a window", |vim| vim.activate_window(Rd(2)).unwrap()),
    ("a Buffer", |vim| vim.opened(Rd(21), None, b"a\n", 3, 0, None)),
    ("an edit", |vim| drop(typed(vim, "x"))),
    ("a call", |vim| vim.left_work()),
];

#[test]
fn work_ends_with_the_text_it_was_over() {
    for (what, leave) in LEAVING {
        let mut vim = midway();
        assert!(vim.working() && vim.marking(), "{what}");
        leave(&mut vim);
        assert!(!vim.working() && !vim.marking(), "{what}");
        let text = String::from(vim.text());
        assert_eq!(vim.substituted(), Effect::Nothing, "{what}");
        assert_eq!(vim.text(), text, "{what}: nothing of it lands");
        assert!(vim.picked((0, 2), "/./d", false), "{what}: another may");
    }
}

#[test]
fn work_stopped_keeps_its_lines_and_ends_the_global() {
    let mut vim = midway();
    vim.stopped();
    assert_eq!(vim.text(), "x\nb\na\n");
    assert!(!vim.working() && !vim.marking());
}

#[test]
fn a_pause_is_taken_once_and_leaves_other_work() {
    let mut vim = Vim::default();
    vim.pause(Pause::Keys);
    assert!(vim.working() && vim.waiting() && vim.state().waiting != 0);
    assert_eq!(vim.resume(), Some(Pause::Keys));
    assert_eq!((vim.resume(), vim.working()), (None, false));
    let mut vim = midway();
    assert_eq!(vim.resume(), None);
    assert!(vim.substituting());
}
