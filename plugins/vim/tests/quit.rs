//! The save queue has to ask Vim about the command already under way.
mod common;

use common::{Vim, as_of, let_go, tapped, typed};
use reovim_client_api::{Key, origin, resolver::Input};
use reovim_plugin_vim::notation::keys;
use std::collections::VecDeque;

fn queue(text: &str) -> VecDeque<Input> {
    keys(text).unwrap().into_iter().map(tapped).collect()
}

#[test]
fn zq_leaves_the_next_command_in_the_queue() {
    let vim = Vim::default();
    assert_eq!(vim.forced_quit_keys(&queue("ZQx"), 0), Some(0..2));
    assert_eq!(vim.forced_quit_keys(&queue("jZQ<CR>"), 0), Some(1..3));
    assert_eq!(vim.forced_quit_keys(&queue("ZxQ"), 0), None);
}

#[test]
fn a_quit_with_an_argument_waits_its_turn() {
    let mut vim = Vim::default();
    assert_eq!(vim.forced_quit_keys(&queue(":q! extra<CR>"), 0), None);
    vim.bind("ZQ", "qa! extra");
    assert_eq!(vim.forced_quit_keys(&queue("ZQ"), 0), None);
}

#[test]
fn a_motion_already_held_by_vim_can_give_back_a_native_quit() {
    let mut vim = Vim::default();
    vim.loaded(b"word\n");
    vim.bind("jx", "set number");
    vim.bind("ZQ", "set number");
    typed(&mut vim, "j");
    let mut keys = queue("ZQ");
    assert_eq!(vim.forced_quit_keys(&keys, 0), Some(0..1));
    vim.key(keys.pop_front().unwrap());
    for input in vim.released().into_iter().rev() {
        keys.push_front(input);
    }
    assert_eq!(vim.forced_quit_keys(&keys, 0), Some(1..3));
}

#[test]
fn a_pure_prefix_has_no_deadline_and_an_edit_still_owns_its_text() {
    let mut vim = Vim::default();
    vim.bind("ZQx", "set number");
    vim.bind("jx", "qa!");
    vim.bind(":x", "cq");
    for keys in ["ZQ", "jZ", "jiZQ", "j:echo ZQ<CR>", ":q! extra<CR>"] {
        assert_eq!(
            vim.forced_quit_keys(&queue(keys), u64::MAX),
            None,
            "{keys}"
        );
    }
}

#[test]
fn a_timed_binding_uses_the_next_press_before_the_idle_clock() {
    let mut vim = Vim::default();
    vim.bind("ZQ", "cq");
    vim.bind("ZQx", "set number");
    let mut keys = queue("ZQx");
    let due = keys[1].press.when + 1_000_000_000;
    keys[2].press.when = due - 1;
    assert_eq!(vim.forced_quit_keys(&keys, due), None);
    keys[2].press.when = due;
    assert_eq!(vim.forced_quit_keys(&keys, due), Some(0..2));
    vim.set("tm=0");
    assert_eq!(vim.forced_quit_keys(&keys, due), None);
    keys.pop_back();
    assert_eq!(vim.forced_quit_keys(&keys, due), Some(0..2));
}

#[test]
fn a_pending_command_owns_its_next_key_even_during_a_save() {
    for input in [
        "2", "d", "f", "t", "m", "r", "\"b", "<C-w>", "<Space>", "i", ":", "/",
        "v", "g",
    ] {
        let mut vim = Vim::default();
        vim.loaded(b"word\n");
        typed(&mut vim, input);
        for quit in ["ZQ", ":qa!<CR>"] {
            assert_eq!(vim.forced_quit_keys(&queue(quit), 0), None, "{input}");
        }
    }
}

#[test]
fn a_recordings_q_still_stops_the_recording() {
    let mut vim = Vim::default();
    vim.loaded(b"word\n");
    typed(&mut vim, "qa");
    assert_eq!(vim.recording(), Some('a'));
    vim.bind("q", "qa!");
    assert_eq!(vim.forced_quit_keys(&queue("q"), 0), None);
    typed(&mut vim, "q");
    assert_eq!(vim.recording(), None);
    assert_eq!(vim.forced_quit_keys(&queue("q"), 0), Some(0..1));
}

#[test]
fn a_mapped_motion_or_an_incomplete_quit_cannot_skip_input() {
    let mut vim = Vim::default();
    let keys = queue("j:qa!<CR>x");
    assert_eq!(vim.forced_quit_keys(&keys, 0), Some(1..6));
    vim.bind_when("j", "echo moved", "", "place=side");
    assert_eq!(vim.forced_quit_keys(&keys, 0), Some(1..6));
    vim.binding_fact("place", "side");
    assert_eq!(vim.forced_quit_keys(&keys, 0), None);
    for line in ["Z", ":q!", ":wq!<CR>", ":cq!<CR>", ":2qa!<CR>"] {
        assert_eq!(vim.forced_quit_keys(&queue(line), 0), None, "{line}");
    }
    assert_eq!(vim.forced_quit_keys(&queue(":q!<C-j>"), 0), Some(0..4));
}

#[test]
fn a_macro_or_released_key_does_not_jump_the_queue() {
    let vim = Vim::default();
    let mut keys = queue("ZQ");
    keys[1] = as_of(Key::Char('Q'), origin::FED);
    assert_eq!(vim.forced_quit_keys(&keys, 0), None);
    keys[1] = let_go(Key::Char('Q'), origin::TYPED);
    assert_eq!(vim.forced_quit_keys(&keys, 0), None);
}

#[test]
fn the_shorter_binding_still_owns_a_late_continuation() {
    let mut vim = Vim::default();
    vim.bind("z", "set number");
    vim.bind("zx", "qa!");
    let mut keys = queue("jzx");
    assert_eq!(vim.forced_quit_keys(&keys, 0), Some(1..3));
    keys[2].press.when = keys[1].press.when + 1_000_000_000;
    assert_eq!(vim.forced_quit_keys(&keys, 0), None);
    typed(&mut vim, "z");
    assert_eq!(vim.forced_quit_keys(&queue("x"), 0), Some(0..1));
    assert_eq!(vim.forced_quit_keys(&queue("ZQ"), 0), None);
    keys.drain(..2);
    assert_eq!(vim.forced_quit_keys(&keys, 0), None);
}
