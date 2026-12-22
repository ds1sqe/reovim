//! The pure engine checks epochs, containment, counts and UTF-8 spans.

mod common;

use common::{on, tapped};
use reovim_plugin_vim::notation::keys;
use reovim_plugin_vim::{Effect, Key, TreeObject, TreeWant, Vim};

fn request(vim: &mut Vim, input: &str) -> TreeWant {
    let mut effect = Effect::Nothing;
    for key in keys(input).unwrap() {
        effect = vim.key(tapped(key));
    }
    let Effect::Tree(want) = effect else { panic!("{effect:?}") };
    want
}

fn object(at: usize, end: usize, kind: &str) -> TreeObject {
    TreeObject { at, end, kind: kind.into() }
}

fn answer(vim: &mut Vim, mut want: TreeWant, objects: &[TreeObject]) -> Effect {
    loop {
        match vim.tree_found(want.epoch, Some(objects)) {
            Effect::Tree(next) => want = next,
            effect => return effect,
        }
    }
}

#[test]
fn inner_on_name_uses_body_and_stale_answers_cannot_resume() {
    let mut vim = on("fn outer() { alpha }\n");
    let want = request(&mut vim, "dif");
    assert!(vim.waiting());
    assert_eq!(vim.tree_found(want.epoch + 1, None), Effect::Nothing);
    assert!(vim.waiting());
    let objects =
        [object(0, 20, "function.outer"), object(13, 18, "function.inner")];
    assert!(matches!(answer(&mut vim, want, &objects), Effect::Edits(_)));
    assert_eq!(vim.text(), "fn outer() {  }\n");
    assert!(!vim.waiting());
}

#[test]
fn counts_and_visual_repeats_choose_distinct_enclosing_intervals() {
    let text = "fn a() { fn b() { x } }\n";
    let objects = [
        object(0, 23, "function.outer"),
        object(9, 21, "function.outer"),
        object(9, 21, "function.outer"),
        object(18, 19, "function.inner"),
        object(9, 21, "function.inner"),
    ];
    let mut vim = on(text);
    common::typed(&mut vim, "18l");
    let want = request(&mut vim, "2daf");
    assert_eq!(want.count, 2);
    answer(&mut vim, want, &objects);
    assert_eq!(vim.text(), "\n");

    let mut vim = on(text);
    common::typed(&mut vim, "18lv");
    let want = request(&mut vim, "af");
    answer(&mut vim, want, &objects);
    let want = request(&mut vim, "af");
    assert_eq!(want.selection, Some((9, 21)));
    answer(&mut vim, want, &objects);
    common::typed(&mut vim, "d");
    assert_eq!(vim.text(), "\n");
}

#[test]
fn cancellation_and_changed_text_invalidate_epochs_and_validate_ranges() {
    let mut vim = on("éclair\n");
    let want = request(&mut vim, "daf");
    let invalid = [object(1, 3, "function.outer")];
    assert_eq!(vim.tree_found(want.epoch, Some(&invalid)), Effect::Nothing);
    assert_eq!(vim.text(), "éclair\n");
    assert!(!vim.waiting());
    let want = request(&mut vim, "daf");
    vim.interrupted();
    assert_eq!(vim.tree_found(want.epoch, Some(&[])), Effect::Nothing);
    let want = request(&mut vim, "daf");
    vim.loaded(b"new text\n");
    assert_eq!(vim.tree_found(want.epoch, Some(&[])), Effect::Nothing);
    assert_eq!(vim.text(), "new text\n");
}

#[test]
fn angle_nodes_precede_the_existing_text_fallback() {
    let mut vim = on("Vec<T> a < 10\n");
    common::typed(&mut vim, "4l");
    let want = request(&mut vim, "di<lt>");
    answer(&mut vim, want, &[object(3, 6, "node")]);
    assert_eq!(vim.text(), "Vec<> a < 10\n");
    let mut vim = on("a < 10\n");
    let want = request(&mut vim, "di<lt>");
    vim.tree_found(want.epoch, None);
    assert_eq!(vim.text(), "a < 10\n");
}

#[test]
fn counts_skip_overlapping_siblings_and_choose_a_parent() {
    let mut vim = on("0123456789abcdef\n");
    common::typed(&mut vim, "7l");
    let want = request(&mut vim, "2daf");
    let objects = [
        object(0, 10, "function.outer"),
        object(5, 15, "function.outer"),
        object(0, 16, "function.outer"),
    ];
    answer(&mut vim, want, &objects);
    assert_eq!(vim.text(), "\n");
}

#[test]
fn a_refused_object_is_no_part_of_what_dot_types() {
    let mut vim = on("ab\ncd\n");
    let want = request(&mut vim, "vaf");
    assert_eq!(answer(&mut vim, want, &[]), Effect::Nothing);
    assert!(vim.rung());
    common::typed(&mut vim, "d");
    let effect = vim.key(tapped(Key::Char('.')));
    assert_eq!(effect, common::fed(&[Key::Char('v'), Key::Char('d')], true));
}
