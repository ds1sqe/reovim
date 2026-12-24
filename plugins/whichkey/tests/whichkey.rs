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
    assert_eq!(due, 1_200_000_000);
    NOW.set(due - 1);
    s.tui.tick().unwrap();
    assert_eq!(s.shown(), "");
    let before = s.tui.frame(80, 24).unwrap().cursor;
    NOW.set(due);
    s.tui.tick().unwrap();
    let frame = s.tui.frame(80, 24).unwrap();
    assert_eq!(frame.cursor, before);
    assert!(frame.lines.iter().any(|line| line.contains("Clear search")));
    assert!(s.shown().contains("f  Clear search"));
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
    assert_eq!(s.deadline(), 1_500_000_000);
    NOW.set(1_499_999_999);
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
    let write = hints.bindings.iter().find(|b| b.keys == "w").unwrap();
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
    assert_eq!(s.deadline(), 1_200_000_000);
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
    assert_eq!(s.deadline(), 1_500_000_000);
    NOW.set(1_499_999_999);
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
        ("a", "autoresize", "on", "off"),
        ("z", "autozoom", "on", "off"),
        ("f", "focuscolumns", "on", "off"),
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
            let label = format!("{key}  {name}");
            let preview = format!("{label}  {before} → {after}");
            assert!(s.shown().contains(&preview), "{}", s.shown());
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
    assert!(
        shown.lines().nth(1).unwrap().starts_with("<Space>q  Short binding"),
        "{shown}"
    );
    assert!(shown.contains("a  3"), "{shown}");
}

#[test]
fn next_keys_group_by_active_leader_and_count_unnamed_groups() {
    let init = "set leader=,\nbind ,xy 1\nbind ,xz 2\nbind ,xa 3";
    let mut s = Scene::with_editor("groups", Editor::with_init(init.into()));
    typed(&mut s.tui, ",");
    NOW.set(s.deadline());
    s.tui.tick().unwrap();
    let shown = s.shown();
    for row in ["w  windows", "g  git", "t  toggles", "x  +3", "u  ui"] {
        assert!(shown.contains(row), "{shown}");
    }
    assert!(!shown.contains("wrap"));
    typed(&mut s.tui, "g");
    NOW.set(s.deadline());
    s.tui.tick().unwrap();
    assert!(s.shown().contains("h  hunks"));
}

#[test]
fn normal_prefixes_wait_but_help_is_immediate_and_passive() {
    let mut s = Scene::new("normal-hints");
    for (key, heading, row) in [
        ("z", "z view", "z  Center cursor line"),
        ("g", "g go", "?  Show keys"),
    ] {
        typed(&mut s.tui, key);
        assert_eq!(s.shown(), "");
        assert_eq!(s.deadline(), NOW.get() + 200_000_000);
        NOW.set(s.deadline());
        s.tui.tick().unwrap();
        let shown = s.shown();
        assert!(shown.starts_with(heading), "{shown}");
        assert!(shown.contains(row), "{shown}");
        typed(&mut s.tui, "<Esc>");
    }
    typed(&mut s.tui, "g?");
    assert!(s.shown().starts_with("keys\n"));
    assert!(s.shown().contains("<Space>  leader"));
    typed(&mut s.tui, "j");
    assert_eq!(s.shown(), "");
    assert_eq!(s.tui.frame(80, 24).unwrap().cursor.0, 1);
}

#[test]
fn window_keys_track_neighbours_and_size_without_waiting() {
    let mut s = Scene::with_editor("mode-hints", Editor::new());
    typed(&mut s.tui, "<Space>w");
    assert_eq!(s.deadline(), 0);
    let frame = s.tui.frame(80, 24).unwrap();
    let dim = |frame: &reovim_client_tui::Frame, label: &str| {
        let i = frame.lines.iter().position(|l| l.contains(label)).unwrap();
        let at = frame.lines[i].find(label).unwrap() as u64;
        frame.runs[i].iter().any(|r| {
            r.from <= at && at < r.to && r.style & reovim_sdk::look::DIM != 0
        })
    };
    assert!(dim(&frame, "h  Go left"));
    assert!(!s.shown().contains("o  Close"));
    typed(&mut s.tui, "|");
    let frame = s.tui.frame(80, 24).unwrap();
    assert!(!dim(&frame, "h  Go left"));
    assert!(dim(&frame, "l  Go right"));
    assert!(s.shown().contains("H  Swap left"));
    assert!(s.shown().contains("o  Close the others"));
    assert!(s.shown().contains("m  Maximize"));
    typed(&mut s.tui, "m");
    assert!(s.shown().contains("m  Make equal"));
    typed(&mut s.tui, "o");
    assert!(!s.shown().contains("o  Close"));
    typed(&mut s.tui, "<Esc>");
    assert_eq!(s.shown(), "");
}

#[test]
fn short_screen_reports_hidden_keys_and_keeps_one_editing_row() {
    let mut s = Scene::with_editor("short-hints", Editor::new());
    typed(&mut s.tui, "<Space>t");
    NOW.set(s.deadline());
    s.tui.tick().unwrap();
    let frame = s.tui.frame(80, 5).unwrap();
    assert!(frame.lines[0].contains("first"));
    assert!(frame.lines[3].contains("… 12 more"), "{:?}", frame.lines);
    let frame = s.tui.frame(80, 24).unwrap();
    assert!(frame.lines.iter().any(|l| l.contains("w  wrap")));
}

#[test]
fn wide_screen_fills_down_then_across_and_keeps_the_status_row() {
    let mut s = Scene::with_editor("columns", Editor::new());
    typed(&mut s.tui, "<Space>t");
    NOW.set(s.deadline());
    s.tui.tick().unwrap();
    let frame = s.tui.frame(200, 10).unwrap();
    assert!(frame.lines[6].starts_with("<Space>t"), "{:?}", frame.lines);
    for label in ["L  relativenumber", "a  autoresize", "g  indentguides"] {
        assert!(frame.lines[7].contains(label), "{:?}", frame.lines);
    }
    for label in ["b  colorscheme", "f  focuscolumns", "… 3 more"] {
        assert!(frame.lines[8].contains(label), "{:?}", frame.lines);
    }
    assert!(!frame.lines[9].contains("wrap"));
}

#[test]
fn a_short_mode_drawer_shows_possible_keys_first() {
    let mut s = Scene::with_editor("dim-last", Editor::new());
    typed(&mut s.tui, "<Space>w");
    let frame = s.tui.frame(80, 10).unwrap();
    assert!(frame.lines[0].contains("first"));
    assert!(frame.lines[7].starts_with("|  Split side by side"));
    assert!(frame.lines[8].contains("… 2 more"), "{:?}", frame.lines);
}

fn delayed(s: &mut Scene, prefix: &str) -> String {
    typed(&mut s.tui, prefix);
    NOW.set(s.deadline());
    s.tui.tick().unwrap();
    s.shown()
}

#[test]
fn own_keys_keep_normal_commands_and_group_names() {
    let mut s = Scene::with_editor("own-keys", Editor::new());
    for (prefix, heading) in [("g", "g go"), ("z", "z view")] {
        delayed(&mut s, prefix);
        let before = s.hints();
        typed(&mut s.tui, "<Esc>");
        let line = format!(":bind {prefix}x \"2\" \"Second\"<CR>");
        typed(&mut s.tui, &line);
        let shown = delayed(&mut s, prefix);
        assert!(shown.contains("x  Second"), "{shown}");
        assert!(shown.starts_with(heading), "{shown}");
        let after = s.hints();
        assert!(after.bindings.ends_with(&before.bindings), "{after:?}");
        typed(&mut s.tui, "<Esc>");
    }
    typed(&mut s.tui, "g?");
    let shown = s.shown();
    assert!(shown.contains("g  go"), "{shown}");
    assert!(shown.contains("z  view"), "{shown}");
    typed(&mut s.tui, "gx");
    assert_eq!(s.tui.frame(80, 24).unwrap().cursor.0, 1);
    typed(&mut s.tui, "gg");
    assert_eq!(s.tui.frame(80, 24).unwrap().cursor.0, 0);
}

#[test]
fn own_keys_replace_only_the_matching_command() {
    let mut s = Scene::with_editor("own-gg", Editor::new());
    typed(&mut s.tui, ":bind gg \"2\" \"Second\"<CR>");
    let shown = delayed(&mut s, "g");
    assert!(shown.contains("g  Second"), "{shown}");
    assert!(!shown.contains("First line"), "{shown}");
    assert!(shown.contains("?  Show keys"), "{shown}");
    typed(&mut s.tui, "g");
    assert_eq!(s.tui.frame(80, 24).unwrap().cursor.0, 1);
}

#[test]
fn own_keys_named_in_a_script_follow_the_leader() {
    let init = r#"bind -group <Leader>n "my notes"
bind <Leader>na 2
bind -group x "extra"
bind xy 1
set leader=,"#;
    let mut s = Scene::with_editor("named", Editor::with_init(init.into()));
    let shown = delayed(&mut s, ",");
    assert!(shown.contains("n  my notes"), "{shown}");
    let shown = delayed(&mut s, "n");
    assert!(shown.starts_with(",n my notes\n"), "{shown}");
    typed(&mut s.tui, "<Esc>g?");
    assert!(s.shown().contains("x  extra"), "{}", s.shown());
    typed(&mut s.tui, "<Esc>:bind -group x \"\"<CR>g?");
    assert!(s.shown().contains("x  +1"), "{}", s.shown());
}

#[test]
fn short_prefix_keeps_only_reachable_continuations() {
    for prefix in ["g", "z"] {
        let init = format!(
            "bind {prefix} \"1\" \"Short\"\nbind {prefix}x \"2\" \"Long\""
        );
        let mut s = Scene::with_editor(
            &format!("short-{prefix}"),
            Editor::with_init(init),
        );
        let shown = delayed(&mut s, prefix);
        let hints = s.hints();
        let docs: Vec<_> =
            hints.bindings.iter().map(|b| b.doc.as_str()).collect();
        assert_eq!(docs, ["Short", "Long"], "{shown}");
        typed(&mut s.tui, "x");
        assert_eq!(s.tui.frame(80, 24).unwrap().cursor.0, 1);
        let line = format!(":bind {prefix}{prefix} \"1\" \"Double\"<CR>");
        typed(&mut s.tui, &line);
        let shown = delayed(&mut s, prefix);
        assert!(shown.contains("Double"), "{shown}");
        typed(&mut s.tui, prefix);
        assert_eq!(s.tui.frame(80, 24).unwrap().cursor.0, 0);
    }
}
