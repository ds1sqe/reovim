//! Delay, focus and typed hint data through the actual Vim provider.

use reovim_client::Host;
use reovim_client::dev::{self, Clip, Want};
use reovim_client_api::chrome::{keymap, whichkey};
use reovim_client_api::{NONE, window};
use reovim_client_tui::Tui;
use reovim_kernel_interface::{Calls, Rights};
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, Stub, typed};
use reovim_sdk::{cell, decode, ops, walk::ROOT};
use std::cell::Cell;
use std::fmt::Write as _;
use std::rc::Rc;

thread_local! { static NOW: Cell<u64> = const { Cell::new(1_000_000_000) }; }
fn clock() -> u64 {
    NOW.get()
}

struct Scene {
    rig: Rig,
    host: Rc<Host>,
    tui: Tui,
}

impl Scene {
    fn new(name: &str) -> Self {
        let editor = Editor::with_init(
            concat!(
                r#"bind <Leader>f "nohlsearch" "Clear search""#,
                "\n",
                r#"bind <Leader>ff "nohlsearch" "Clear again""#,
                "\n",
                "bind <Leader>w write\n",
                "bind <Leader>z no_such_command\n",
                r#"bind <Leader>tw "se invwrap" "Toggle wrap""#
            )
            .into(),
        );
        Self::with_editor(name, editor)
    }

    fn with_editor(name: &str, editor: Rc<Editor>) -> Self {
        NOW.set(1_000_000_000);
        let rig = Rig::new(name);
        rig.file("one", b"first\nsecond\n");
        let host = Rc::new(Host::over(rig.client(), clock));
        for (name, plugin) in [
            ("term", reovim_sdk::env::surface()),
            ("fipe", reovim_plugin_fipe::boot()),
        ] {
            host.load(name, plugin.module, plugin.drivers).unwrap();
        }
        let dev = dev::boot(
            &host,
            Box::new(move |want| match want {
                Want::Cell => Some(("vim".into(), editor.booted())),
                _ => Some((
                    "cli".into(),
                    Stub::booted(
                        &Rc::new(std::cell::RefCell::new(Vec::new())),
                        "other",
                    ),
                )),
            }),
            Clip::none(),
            "",
            Some("one"),
            None,
            "",
        )
        .unwrap();
        let prompt = reovim_plugin_minibuffer::boot();
        host.load("minibuffer", prompt.module, prompt.drivers).unwrap();
        let plugin = reovim_plugin_whichkey::boot();
        host.load("whichkey", plugin.module, plugin.drivers).unwrap();
        let mut tui = Tui::open(host.clone(), dev).unwrap();
        tui.frame(80, 24).unwrap();
        Self { rig, host, tui }
    }

    fn deadline(&self) -> u64 {
        let own = self.host.own();
        let mut ctx: &dyn Calls = &own;
        let rd = cell::resolve(ctx, ROOT, "/self/dev/regions/whichkey/view")
            .unwrap();
        let h = ctx.open(rd, Rights::READ).unwrap();
        let result = whichkey::Call(&mut ctx, h).deadline().unwrap();
        ops::close(ctx, h).unwrap();
        result
    }

    fn shown(&self) -> String {
        let ctx = self.host.own();
        let rd = cell::resolve(&ctx, ROOT, "/self/whichkey/view").unwrap();
        let view: window::View =
            decode(&ops::bytes(&ctx, rd).unwrap()).unwrap();
        if view.over == NONE {
            return String::new();
        }
        String::from_utf8(ops::bytes(&ctx, view.over).unwrap()).unwrap()
    }

    fn hints(&self) -> keymap::Hints {
        let own = self.host.own();
        let mut ctx: &dyn Calls = &own;
        let rd = cell::resolve(ctx, ROOT, "/self/vim/keymap").unwrap();
        let h = ctx.open(rd, Rights::READ).unwrap();
        let result = keymap::Call(&mut ctx, h).current().unwrap();
        ops::close(ctx, h).unwrap();
        result
    }
}

#[test]
fn waits_then_shows_docs_without_moving_the_editing_cursor() {
    let mut s = Scene::new("whichkey-delay");
    typed(&mut s.tui, "<Space>");
    assert_eq!(s.shown(), "");
    let due = s.deadline();
    assert_eq!(due, 1_500_000_000);
    NOW.set(due - 1);
    s.tui.tick().unwrap();
    assert_eq!(s.shown(), "");
    let before = s.tui.frame(80, 24).unwrap().cursor;
    NOW.set(due);
    s.tui.tick().unwrap();
    let frame = s.tui.frame(80, 24).unwrap();
    assert_eq!(frame.cursor, before);
    assert!(frame.lines.iter().any(|line| line.contains("Clear search")));
    assert!(s.shown().contains("<Leader>f"));
    assert_eq!(s.deadline(), 0);
    typed(&mut s.tui, "<Esc>");
    assert_eq!(s.shown(), "");
    assert_eq!(s.hints().prefix, "");
}

#[test]
fn changed_prefix_restarts_and_quick_complete_sequence_stays_hidden() {
    let mut s = Scene::new("whichkey-restart");
    typed(&mut s.tui, "<Space>");
    NOW.set(1_300_000_000);
    typed(&mut s.tui, "f");
    assert_eq!(s.deadline(), 1_800_000_000);
    NOW.set(1_600_000_000);
    s.tui.tick().unwrap();
    assert_eq!(s.shown(), "");
    typed(&mut s.tui, "f");
    assert_eq!(s.shown(), "");
    assert_eq!(s.deadline(), 0);
    assert_eq!(s.hints().prefix, "");
    NOW.set(3_000_000_000);
    s.tui.tick().unwrap();
    assert_eq!(s.shown(), "");
}

#[test]
fn metadata_fallback_and_tiny_geometry_keep_the_editing_row() {
    let mut s = Scene::new("whichkey-fallback");
    typed(&mut s.tui, "<Space>");
    let hints = s.hints();
    let write = hints.bindings.iter().find(|b| b.keys == "<Leader>w").unwrap();
    assert_eq!(write.line, "write");
    assert!(write.doc.contains("Write"), "{}", write.doc);
    NOW.set(s.deadline());
    s.tui.tick().unwrap();
    let frame = s.tui.frame(1, 1).unwrap();
    assert_eq!(frame.cursor, (0, 0));
    assert_eq!(frame.lines.first().map(String::as_str), Some("f"));
    let frame = s.tui.frame(80, 24).unwrap();
    assert!(frame.lines.iter().any(|line| line.contains("Clear search")));
}

#[test]
fn changing_owner_hides_hints_until_the_editor_returns() {
    let mut s = Scene::new("whichkey-owner-gone");
    typed(&mut s.tui, "<Space>");
    NOW.set(s.deadline());
    s.tui.tick().unwrap();
    assert!(s.shown().contains("Clear search"));
    for key in reovim_client_api::notation::keys(":cli<CR>").unwrap() {
        assert!(s.tui.key(key).is_ok(), "failed key {key:?}");
    }
    assert_eq!(s.shown(), "");
    assert_eq!(s.deadline(), 0);
    reovim_client_region::Region::of(&s.host.own())
        .unwrap()
        .backs(&s.host.own())
        .unwrap();
    s.tui.tick().unwrap();
    assert_eq!(s.shown(), "");
    typed(&mut s.tui, "<Space>");
    NOW.set(s.deadline());
    s.tui.tick().unwrap();
    assert!(s.shown().contains("Clear search"));
}

#[test]
fn deadline_uses_cached_hints_without_a_server_round_trip() {
    let mut s = Scene::new("whichkey-idle-wire");
    typed(&mut s.tui, "<Space>");
    let until = s.deadline();
    NOW.set(until - 1);
    let before = s.rig.sent();
    s.tui.tick().unwrap();
    let idle = s.rig.sent() - before;
    NOW.set(until);
    let before = s.rig.sent();
    s.tui.tick().unwrap();
    assert_eq!(s.rig.sent() - before, idle);
    assert!(s.shown().contains("Clear search"));
}

#[test]
fn passive_role_refuses_focus_and_only_forwards_its_own_deadline() {
    let s = Scene::new("whichkey-passive-rights");
    let own = s.host.own();
    let mut ctx: &dyn Calls = &own;
    let regions = cell::resolve(ctx, ROOT, "/self/dev/regions").unwrap();
    let view = cell::resolve(ctx, ROOT, "/self/whichkey/view").unwrap();
    let h = ctx.open(regions, Rights::WRITE).unwrap();
    assert_eq!(
        reovim_client_api::chrome::regions::Call(&mut ctx, h).focus(view),
        Err(reovim_kernel_interface::Error::Invalid)
    );
    ops::close(ctx, h).unwrap();
    let bound =
        cell::resolve(ctx, ROOT, "/self/dev/regions/whichkey/view").unwrap();
    let h = ctx.open(bound, Rights::READ).unwrap();
    assert_eq!(
        reovim_client_api::chrome::notification::Call(&mut ctx, h).deadline(),
        Err(reovim_kernel_interface::Error::Unsupported)
    );
    ops::close(ctx, h).unwrap();
}

#[test]
fn a_prefix_completed_and_restarted_in_one_frame_gets_a_new_delay() {
    let mut s = Scene::new("whichkey-same-frame-restart");
    typed(&mut s.tui, "<Space>");
    assert_eq!(s.deadline(), 1_500_000_000);
    NOW.set(1_300_000_000);
    let ctx = s.host.own();
    let keyboard =
        cell::resolve(&ctx, ROOT, "/self/dev/input/keyboard").unwrap();
    let bytes =
        [reovim_client_api::Key::Char('z'), reovim_client_api::Key::Char(' ')]
            .into_iter()
            .flat_map(|key| key.code().to_le_bytes())
            .collect();
    ops::put(&ctx, keyboard, bytes).unwrap();
    s.tui.tick().unwrap();
    assert_eq!(s.deadline(), 1_800_000_000);
    NOW.set(1_600_000_000);
    s.tui.tick().unwrap();
    assert_eq!(s.shown(), "");
}

#[test]
fn hints_follow_a_split_context_and_return_after_it_closes() {
    let mut s = Scene::new("whichkey-window-focus");
    typed(&mut s.tui, "<C-w>v");
    s.tui.frame(80, 24).unwrap();
    typed(&mut s.tui, "<Space>");
    let due = s.deadline();
    assert!(due > NOW.get());
    NOW.set(due);
    s.tui.tick().unwrap();
    assert!(s.shown().contains("Clear search"));
    typed(&mut s.tui, "<Esc><C-w>W<C-w>c");
    s.tui.frame(80, 24).unwrap();
    typed(&mut s.tui, "<Space>");
    let due = s.deadline();
    assert!(due > NOW.get());
    NOW.set(due);
    s.tui.tick().unwrap();
    assert!(s.shown().contains("Clear search"));
}

#[test]
fn a_bound_toggle_previews_then_reports_its_new_state() {
    let mut s = Scene::new("whichkey-toggle");
    for (preview, feedback) in
        [("wrap  off → on", "wrap: on"), ("wrap  on → off", "wrap: off")]
    {
        typed(&mut s.tui, "<Space>t");
        NOW.set(s.deadline());
        s.tui.tick().unwrap();
        assert!(s.shown().contains(preview), "{}", s.shown());
        typed(&mut s.tui, "w");
        let frame = s.tui.frame(80, 24).unwrap();
        assert!(frame.status.contains(feedback), "{}", frame.status);
    }
}

#[test]
fn default_toggle_keys_show_and_apply_both_transitions() {
    let mut s = Scene::with_editor("default-toggle-keys", Editor::new());
    for (key, name, opening, changed) in [
        ("w", "wrap", "off", "on"),
        ("l", "number", "off", "on"),
        ("L", "relativenumber", "off", "on"),
        ("g", "indentguides", "on", "off"),
        ("h", "hlsearch", "off", "on"),
        ("b", "colorscheme", "default", "alternate"),
        ("c", "conceal", "on", "off"),
        ("T", "syntax", "on", "off"),
    ] {
        for (before, after) in [(opening, changed), (changed, opening)] {
            typed(&mut s.tui, "<Space>t");
            NOW.set(s.deadline());
            s.tui.tick().unwrap();
            let label = format!("<Leader>t{key}  {name}");
            let preview = format!("{label}  {before} → {after}");
            assert!(s.shown().lines().any(|l| l == preview), "{}", s.shown());
            typed(&mut s.tui, key);
            let frame = s.tui.frame(80, 24).unwrap();
            let feedback = format!("{name}: {after}");
            assert!(frame.status.contains(&feedback), "{}", frame.status);
        }
    }
}

#[test]
fn ambiguous_prefix_shows_its_own_line_among_many_continuations() {
    let mut init = String::from("bind <Space>q \"2\" \"Short binding\"\n");
    for key in 'a'..='j' {
        writeln!(init, "bind <Leader>q{key} 3").unwrap();
    }
    let mut s = Scene::with_editor("whichkey-exact", Editor::with_init(init));
    typed(&mut s.tui, "<Space>q");
    NOW.set(s.deadline());
    s.tui.tick().unwrap();
    let shown = s.shown();
    assert!(shown.lines().any(|l| l == "<Space>q  Short binding"), "{shown}");
    assert!(shown.lines().any(|l| l.starts_with("<Leader>qa  ")), "{shown}");
}
