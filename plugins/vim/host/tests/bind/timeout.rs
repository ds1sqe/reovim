//! Binding resolution on the focused editor turn, with no hint drawer.
use super::{Clip, Editor, Host, Rc, Rig, Tui, cat, common, lines, opened};
use reovim_client_api::Key;
use reovim_rig::typed;
use reovim_sdk::{cell, ops, walk::ROOT};
use std::cell::Cell;

const START: u64 = 1_000_000_000;
thread_local! { static NOW: Cell<u64> = const { Cell::new(START) }; }

fn scene(name: &str) -> (Rig, Tui, Rc<Host>) {
    NOW.set(START);
    let rig = Rig::new(name);
    rig.file("plan", b"first\nsecond\nthird\n");
    let host = Rc::new(Host::over(rig.client(), || NOW.get()));
    for (name, plugin) in [
        ("term", reovim_sdk::env::surface()),
        ("fipe", reovim_plugin_fipe::boot()),
    ] {
        host.load(name, plugin.module, plugin.drivers).unwrap();
    }
    let editor =
        Editor::with_init("bind <Leader>q 2\nbind <Leader>qa 3\n".into());
    let mut tui = opened(
        &host,
        common::one(editor),
        Clip::none(),
        "",
        Some("plan"),
        None,
    )
    .unwrap();
    tui.frame(80, 24).unwrap();
    (rig, tui, host)
}

#[test]
fn idle_turn_runs_the_shorter_binding_once_at_its_deadline() {
    let (_rig, mut tui, host) = scene("binding-idle");
    for (setting, delay) in [("", 1000), (":set timeoutlen=37<CR>", 37)] {
        typed(&mut tui, setting);
        typed(&mut tui, "gg<Space>q");
        let due = NOW.get() + delay * 1_000_000;
        NOW.set(due - 1);
        tui.tick().unwrap();
        assert_eq!(tui.frame(80, 24).unwrap().cursor.0, 0);
        NOW.set(due);
        tui.tick().unwrap();
        assert_eq!(tui.frame(80, 24).unwrap().cursor.0, 1);
        typed(&mut tui, "j");
        tui.tick().unwrap();
        assert_eq!(tui.frame(80, 24).unwrap().cursor.0, 2);
    }
    assert_eq!(cat(&host, "options/timeoutlen"), "37\n");
}

#[test]
fn queued_extension_uses_arrival_time_even_when_served_late() {
    for (offset, expected) in [(999_999_999, 2), (1_000_000_000, 1)] {
        let (_rig, mut tui, host) = scene("binding-arrival");
        typed(&mut tui, "<Space>q");
        NOW.set(START + offset);
        let ctx = host.own();
        let rd = cell::resolve(&ctx, ROOT, "/self/dev/input/keyboard").unwrap();
        ops::put(&ctx, rd, Key::Char('a').code().to_le_bytes().into()).unwrap();
        NOW.set(START * 4);
        tui.tick().unwrap();
        assert_eq!(tui.frame(80, 24).unwrap().cursor.0, expected);
        let mode = if expected == 1 { "insert\n" } else { "normal\n" };
        assert_eq!(cat(&host, "mode"), mode);
    }
}

#[test]
fn mismatch_acts_on_the_result_and_can_start_a_new_binding() {
    let (_rig, mut tui, _host) = scene("binding-mismatch");
    typed(&mut tui, "<Space>qx");
    assert_eq!(lines(&mut tui)[..3], ["first", "econd", "third"]);
    typed(&mut tui, ":bind x 3<CR>gg<Space>qx");
    assert_eq!(tui.frame(80, 24).unwrap().cursor.0, 2);
    assert_eq!(lines(&mut tui)[..3], ["first", "econd", "third"]);
}

#[test]
fn pure_prefix_and_vim_pending_commands_survive_idle_turns() {
    let (_rig, mut tui, host) = scene("binding-pending");
    typed(&mut tui, "<Space>");
    NOW.set(START * 30);
    tui.tick().unwrap();
    typed(&mut tui, "qa");
    assert_eq!(tui.frame(80, 24).unwrap().cursor.0, 2);
    for key in ["d", "g", "z", "2", "\"a", "<C-w>"] {
        typed(&mut tui, key);
        let pending = cat(&host, "pending");
        assert!(!pending.is_empty(), "{key}");
        NOW.set(NOW.get() + START * 2);
        tui.tick().unwrap();
        assert_eq!(cat(&host, "pending"), pending, "{key}");
        typed(&mut tui, "<Esc>");
    }
}

#[test]
fn zero_timeout_decodes_keys_in_one_keyboard_write() {
    let (_rig, mut tui, host) = scene("binding-batch");
    typed(&mut tui, ":set tm=0<CR>");
    let ctx = host.own();
    let board = cell::resolve(&ctx, ROOT, "/self/dev/input/keyboard").unwrap();
    let bytes = " qa".chars().flat_map(|c| Key::Char(c).code().to_le_bytes());
    ops::put(&ctx, board, bytes.collect()).unwrap();
    NOW.set(START * 4);
    tui.tick().unwrap();
    assert_eq!(tui.frame(80, 24).unwrap().cursor.0, 2);
    assert_eq!(cat(&host, "mode"), "normal\n");
}

fn waiting(origins: [u64; 2]) -> reovim_plugin_vim::Vim {
    use reovim_client_api::{NONE, keyboard::Press};
    use reovim_plugin_vim::{Vim, keyed};
    let mut vim = Vim::default();
    vim.loaded(b"one\ntwo\nthree\n");
    vim.bind("<Leader>q", "2");
    vim.bind("<Leader>qa", "1");
    let press = Press { key: 0, when: START, source: NONE };
    for (c, origin) in [' ', 'q'].into_iter().zip(origins) {
        vim.key(keyed(Key::Char(c), origin, &press));
    }
    vim
}

#[test]
fn every_key_of_a_timed_binding_must_be_typed() {
    use reovim_client_api::origin::{FED, TYPED};
    for origins in [[FED, FED], [FED, TYPED], [TYPED, FED]] {
        let mut vim = waiting(origins);
        assert_eq!(vim.binding_state().0, [Key::Char(' '), Key::Char('q')]);
        assert_eq!(vim.binding_deadline(), None);
        assert_eq!(vim.settle_binding(u64::MAX, None), None);
    }
}

#[test]
fn rebinding_the_waiting_keys_replaces_the_shorter_command() {
    let mut vim = waiting([reovim_client_api::origin::TYPED; 2]);
    vim.bind("<Leader>q", "3");
    assert!(vim.settle_binding(START * 2, None).is_some());
    assert_eq!(vim.position().0, 2);
}

#[test]
fn unbinding_the_waiting_keys_disarms_the_command() {
    let mut vim = waiting([reovim_client_api::origin::TYPED; 2]);
    vim.bind("<Leader>q", "");
    assert_eq!(vim.settle_binding(START * 2, None), None);
}

#[test]
fn moving_the_leader_disarms_the_old_spelling() {
    let mut vim = waiting([reovim_client_api::origin::TYPED; 2]);
    vim.set("leader=,");
    assert_eq!(vim.settle_binding(START * 2, None), None);
}

#[test]
fn changing_timeoutlen_moves_the_deadline_of_an_armed_binding() {
    let mut vim = waiting([reovim_client_api::origin::TYPED; 2]);
    assert_eq!(vim.binding_deadline(), Some(START * 2));
    vim.set("tm=42");
    let due = START + 42_000_000;
    assert_eq!(vim.settle_binding(due - 1, None), None);
    assert!(vim.settle_binding(due, None).is_some());
    assert_eq!(vim.position().0, 1);
}
