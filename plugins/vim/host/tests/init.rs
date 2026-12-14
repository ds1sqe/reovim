//! Captured startup lines use the same command path as typed lines.

mod common;
#[path = "common/stepped.rs"]
mod stepped;

use std::rc::Rc;

use common::one;
use reovim_client::Host;
use reovim_client::dev::{Clip, Table, Want};
use reovim_client_api::Key;
use reovim_client_tui::{Step, Tui};
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, Seen, Stub, lines, opened, said, typed};
use reovim_sdk::walk::ROOT;
use reovim_sdk::{cell, log, ops};

fn rig(name: &str) -> Rig {
    let rig = Rig::new(name);
    rig.file("a", b"one\nTwo\n");
    rig.file("b", b"other\n");
    rig.file("c", b"one\nTwo\none\n");
    rig.file("out", b"");
    rig
}

fn editor(host: &Rc<Host>, init: &str, file: &str) -> Tui {
    opened(
        host,
        one(Editor::with_init(init.into())),
        Clip::none(),
        "",
        Some(file),
        None,
    )
    .unwrap()
}

fn entries(host: &Rc<Host>) -> Vec<(u8, String)> {
    let ctx = host.own();
    let rd = cell::resolve(&ctx, ROOT, "/sys/log").unwrap();
    log::parse(&ops::bytes(&ctx, rd).unwrap())
        .iter()
        .filter(|entry| entry.text().starts_with("init:"))
        .map(|entry| (entry.level, entry.text()))
        .collect()
}

fn held(host: &Rc<Host>, init: &str) -> (Rc<Editor>, Tui) {
    let vim = Editor::with_init(init.into());
    vim.hold_init(true);
    let tui = opened(host, one(vim.clone()), Clip::none(), "", Some("a"), None)
        .unwrap();
    (vim, tui)
}

#[test]
fn held_keys_keep_order_and_run_after_the_user_binding_override() {
    let rig = rig("init-held-keys");
    let host = rig.utilities();
    let (vim, mut tui) = held(&host, "bind <C-CR> set ic\n");
    for key in [
        Key::CtrlEnter,
        Key::Char('i'),
        Key::Char('A'),
        Key::Char('B'),
        Key::Esc,
    ] {
        tui.key(key).unwrap();
    }
    assert_eq!(lines(&mut tui)[..2], ["one", "Two"]);
    let option =
        cell::resolve(&host.own(), ROOT, "/self/vim/options/ignorecase")
            .unwrap();
    assert_eq!(ops::bytes(&host.own(), option).unwrap(), b"0\n");
    vim.hold_init(false);
    assert_eq!(tui.tick().unwrap(), Step::Changed);
    assert_eq!(lines(&mut tui)[..2], ["ABone", "Two"]);
    assert_eq!(ops::bytes(&host.own(), option).unwrap(), b"1\n");
    assert_eq!(rig.disk("a"), b"one\nTwo\n");
}

#[test]
fn held_visual_init_changes_the_next_frame_once() {
    let rig = rig("init-held-visual");
    let host = rig.utilities();
    let (vim, mut tui) = held(&host, "set nu\ncolorscheme alternate\n");
    let first = tui.frame(80, 24).unwrap();
    assert_eq!(first.lines[0], "one");
    vim.hold_init(false);
    assert_eq!(tui.tick().unwrap(), Step::Changed);
    let configured = tui.frame(80, 24).unwrap();
    assert!(configured.lines[0].contains("1 one"));
    assert_ne!(configured.runs, first.runs);
    assert_eq!(tui.tick().unwrap(), Step::Same);
    assert_eq!(tui.frame(80, 24).unwrap(), configured);
    assert_eq!(rig.disk("a"), b"one\nTwo\n");
}

#[test]
fn held_quit_precedes_a_buffered_edit() {
    let rig = rig("init-held-quit");
    let host = rig.utilities();
    let (vim, mut tui) = held(&host, "q\n");
    tui.key(Key::Char('x')).unwrap();
    assert_eq!(lines(&mut tui)[0], "one");
    vim.hold_init(false);
    assert_eq!(tui.tick().unwrap(), Step::Quit(0));
    assert_eq!(vim.text(), "one\nTwo\n");
}

#[test]
fn releasing_failed_defaults_preserves_the_buffered_key() {
    let rig = rig("init-held-failure");
    let host = rig.utilities();
    let (vim, mut tui) = held(&host, "");
    let budget = cell::resolve(&host.own(), ROOT, "/self/fipe/budget").unwrap();
    ops::put(&host.own(), budget, b"0".to_vec()).unwrap();
    tui.key(Key::Char('x')).unwrap();
    vim.hold_init(false);
    tui.tick().unwrap();
    assert!(tui.frame(80, 24).unwrap().status.ends_with(": Invalid"));
    assert_eq!(vim.text(), "one\nTwo\n");
    ops::put(&host.own(), budget, b"1000000".to_vec()).unwrap();
    tui.tick().unwrap();
    assert_eq!(lines(&mut tui)[..2], ["ne", "Two"]);
}

#[test]
fn first_frame_is_ready_for_default_modified_enter_bindings() {
    for key in [Key::ShiftEnter, Key::CtrlEnter] {
        for insert in [false, true] {
            startup_key(key, insert);
        }
    }
}

fn startup_key(key: Key, insert: bool) {
    let rig = rig("init-first-frame-key");
    rig.file("note.fipe", b"1 + 1\n");
    let host = rig.utilities();
    let vim = Editor::new();
    let owner = stepped::Owner::new(host.clone(), vim.clone());
    let tui = opened(
        &host,
        one(vim.clone()),
        Clip::none(),
        "",
        Some("note.fipe"),
        None,
    )
    .unwrap();
    let mut tui = owner.with(tui);
    tui.frame(80, 24).unwrap();
    if insert {
        tui.key(Key::Char('i')).unwrap();
    }
    let notation = match key {
        Key::ShiftEnter => "<S-CR>",
        Key::CtrlEnter => "<C-CR>",
        _ => unreachable!(),
    };
    stepped::typed(&mut tui, notation);
    assert_eq!(lines(&mut tui)[..2], ["1 + 1", "2"]);
    assert_eq!(vim.text(), "1 + 1\n");
}

#[test]
fn failed_defaults_retry_before_consuming_keys() {
    let rig = rig("init-defaults-failure");
    let host = rig.host();
    let vim = Editor::new();
    let mut tui =
        opened(&host, one(vim.clone()), Clip::none(), "", Some("a"), None)
            .unwrap();
    let fipe = reovim_plugin_fipe::boot();
    host.load("fipe", fipe.module, fipe.drivers).unwrap();
    let ctx = host.own();
    let budget = cell::resolve(&ctx, ROOT, "/self/fipe/budget").unwrap();
    ops::put(&ctx, budget, b"0".to_vec()).unwrap();
    tui.key(Key::Char('x')).unwrap();
    assert!(tui.frame(80, 24).unwrap().status.ends_with(": Invalid"));
    for _ in 0..2 {
        tui.tick().unwrap();
        assert!(tui.frame(80, 24).unwrap().status.ends_with(": Invalid"));
        assert_eq!(vim.text(), "one\nTwo\n");
    }
    ops::put(&ctx, budget, b"1000000".to_vec()).unwrap();
    tui.tick().unwrap();
    assert_eq!(lines(&mut tui)[..2], ["ne", "Two"]);
}

#[test]
fn the_lines_run_once_across_a_second_start() {
    let rig = rig("init-once");
    let mut tui = editor(&rig.utilities(), "cat a | append out\n", "a");
    assert_eq!(rig.disk("out"), b"one\nTwo\n");
    typed(&mut tui, ":e b<CR>");
    tui.tick().unwrap();
    assert_eq!(lines(&mut tui)[..1], ["other"]);
    assert_eq!(rig.disk("out"), b"one\nTwo\n");
}

#[test]
fn blank_and_hash_lines_are_skipped() {
    let rig = rig("init-blank");
    let host = rig.utilities();
    let mut tui = editor(&host, "\n# x\n  \n", "a");
    assert_eq!(entries(&host), [] as [(u8, String); 0]);
    assert_eq!(lines(&mut tui)[..2], ["one", "Two"]);
}

#[test]
fn a_check_error_refuses_every_effect_and_counts_comments() {
    let rig = rig("init-refused");
    let host = rig.searching(None);
    let mut tui =
        editor(&host, "set ic\n# counted\nnosuch\ncat a | put out\n", "a");
    assert_eq!(rig.disk("out"), b"");
    let diagnostics = entries(&host);
    assert!(
        diagnostics.iter().any(|(level, text)| *level == 4
            && text == "init:3: E492: Not an editor command: nosuch"),
        "{diagnostics:?}"
    );
    assert_eq!(said(&mut tui), "");
    typed(&mut tui, "/two<CR>");
    assert!(said(&mut tui).contains("E486"));
    assert_eq!(lines(&mut tui)[..2], ["one", "Two"]);
}

#[test]
fn a_run_error_is_logged_and_later_lines_run() {
    let rig = rig("init-run-error");
    let host = rig.searching(None);
    let mut tui =
        editor(&host, "set ic\nset nosuch\npwd\ncat a | put out\n", "a");
    assert_eq!(rig.disk("out"), b"one\nTwo\n");
    assert_eq!(
        entries(&host),
        [
            (4, "init:2: E518: Unknown option: nosuch".into()),
            (6, "init:3: /module/fs/root".into()),
        ]
    );
    assert_eq!(said(&mut tui), "");
    typed(&mut tui, "/two<CR>x");
    assert_eq!(lines(&mut tui)[..2], ["one", "wo"]);
}

#[test]
fn syntax_and_type_errors_refuse_the_whole_unit() {
    for invalid in ["bad: I64 = True", "}"] {
        let rig = rig("init-check-error");
        let host = rig.utilities();
        let _tui =
            editor(&host, &format!("cat a | put out\n\n{invalid}\n"), "a");
        assert_eq!(rig.disk("out"), b"");
        let diagnostics = entries(&host);
        assert!(diagnostics.iter().any(|(level, text)|
            *level == 4 && text.starts_with("init:3:")
        ), "{diagnostics:?}");
    }
}

#[test]
fn a_fault_stops_the_rest_of_the_file() {
    let rig = rig("init-fault");
    let host = rig.utilities();
    let _tui = editor(&host, "set ic\ncat /missing\ncat a | put out\n", "a");
    assert_eq!(rig.disk("out"), b"");
    let diagnostics = entries(&host);
    assert!(
        diagnostics
            .iter()
            .any(|(_, text)| text.starts_with("init:2:")
                && text.contains("host:")),
        "{diagnostics:?}"
    );
}

#[test]
fn source_checks_and_runs_the_same_surface_unit() {
    let rig = rig("init-source");
    rig.file("good", b"set ic scs\nbind <Space>w write\n");
    rig.file("bad", b"set noic\n# counted\nnosuch\n");
    let host = rig.searching(None);
    let mut tui = editor(&host, "", "a");
    typed(&mut tui, ":source good<CR>");
    typed(&mut tui, ":source bad<CR>");
    assert!(
        said(&mut tui)
            .contains("/bad:3:1: E492: Not an editor command: nosuch"),
        "{}",
        said(&mut tui)
    );
    typed(&mut tui, "/two<CR>x w");
    common::settled(&host, &mut tui);
    assert_eq!(rig.disk("a"), b"one\nwo\n");
}

#[test]
fn set_runs_as_typed() {
    let rig = rig("init-set");
    let mut tui = editor(&rig.searching(None), "set ic scs\n", "a");
    typed(&mut tui, "/two<CR>x");
    assert_eq!(lines(&mut tui)[..2], ["one", "wo"]);
}

#[test]
fn what_start_said_outlives_the_run() {
    let rig = rig("init-start-said");
    let mut tui = editor(&rig.utilities(), "nosuch\npwd\n", "new");
    assert_eq!(said(&mut tui), "\"new\" [New]");
}

#[test]
fn a_directory_first_runs_it_at_the_first_vim() {
    let rig = rig("init-directory");
    let host = rig.utilities();
    let ctx = host.own();
    let a = cell::resolve(&ctx, ROOT, "/module/fs/root/a").unwrap();
    let vim = Editor::with_init("cat a | put out\ne b\n".into());
    let seen = Seen::default();
    let table: Table = Box::new(move |want| match want {
        Want::Container => Some((
            "picker".into(),
            Stub::typing(
                &seen,
                "listing",
                Box::new(move |ctx, region, _| region.opens(ctx, a, "")),
            ),
        )),
        Want::Cell => Some(("vim".into(), vim.booted())),
        Want::Named(_) => None,
    });
    let mut tui =
        opened(&host, table, Clip::none(), "", Some("."), None).unwrap();
    tui.frame(80, 24).unwrap();
    assert_eq!(rig.disk("out"), b"");
    typed(&mut tui, "l");
    assert_eq!(rig.disk("out"), b"one\nTwo\n");
    assert_eq!(lines(&mut tui)[..2], ["one", "Two"]);
    tui.tick().unwrap();
    assert_eq!(lines(&mut tui)[..1], ["other"]);
}

#[test]
fn directory_first_vim_frame_is_ready_for_default_bindings() {
    let rig = rig("init-directory-defaults");
    rig.file("note.fipe", b"1 + 1\n");
    let host = rig.utilities();
    let a =
        cell::resolve(&host.own(), ROOT, "/module/fs/root/note.fipe").unwrap();
    let vim = Editor::new();
    let owner = stepped::Owner::new(host.clone(), vim.clone());
    let seen = Seen::default();
    let table: Table = Box::new(move |want| match want {
        Want::Container => Some((
            "picker".into(),
            Stub::typing(
                &seen,
                "listing",
                Box::new(move |ctx, region, _| region.opens(ctx, a, "")),
            ),
        )),
        Want::Cell => Some(("vim".into(), vim.booted())),
        Want::Named(_) => None,
    });
    let mut tui =
        opened(&host, table, Clip::none(), "", Some("."), None).unwrap();
    tui.frame(80, 24).unwrap();
    typed(&mut tui, "l");
    assert_eq!(lines(&mut tui)[..1], ["1 + 1"]);
    let mut tui = owner.with(tui);
    stepped::typed(&mut tui, "<S-CR>");
    assert_eq!(lines(&mut tui)[..2], ["1 + 1", "2"]);
}

#[test]
fn a_line_that_leaves_ends_the_run() {
    for command in ["e b", "cli", "q", "explore"] {
        let rig = rig(&format!("init-leaves-{}", command.replace(' ', "-")));
        let host = rig.utilities();
        let vim = Editor::with_init(format!("{command}\ncat a | put out\n"));
        let seen = Seen::default();
        let table: Table = Box::new(move |want| match want {
            Want::Cell => Some(("vim".into(), vim.booted())),
            _ => Some(("stub".into(), Stub::booted(&seen, "left"))),
        });
        let _tui =
            opened(&host, table, Clip::none(), "", Some("a"), None).unwrap();
        assert_eq!(rig.disk("out"), b"", "{command}");
        let diagnostics = entries(&host);
        assert!(
            diagnostics
                .iter()
                .any(|(_, text)| text == &format!("init:1 {command}: Closed")),
            "{diagnostics:?}"
        );
    }
}

#[test]
fn a_failed_set_keeps_the_effects_of_its_valid_options() {
    let rig = rig("init-partial-set");
    let host = rig.searching(None);
    let mut tui = editor(&host, "set ic nosuch\n", "a");
    typed(&mut tui, "/two<CR>x");
    assert_eq!(lines(&mut tui)[..2], ["one", "wo"]);
    assert_eq!(
        entries(&host),
        [(4, "init:1: E518: Unknown option: nosuch".into())]
    );
}

#[test]
fn adjacent_global_lines_are_independent_undo_steps() {
    let rig = rig("init-global-steps");
    let mut tui = editor(&rig.utilities(), "g/one/s//a/\ng/a/s//b/\n", "c");
    assert_eq!(lines(&mut tui)[..3], ["b", "Two", "b"]);
    typed(&mut tui, "u");
    assert_eq!(lines(&mut tui)[..3], ["a", "Two", "a"]);
    typed(&mut tui, "u");
    assert_eq!(lines(&mut tui)[..3], ["one", "Two", "one"]);
}

#[test]
fn changing_directory_affects_later_vim_commands_in_the_unit() {
    let rig = rig("init-cwd");
    std::fs::create_dir(rig.dir().join("child")).unwrap();
    let host = rig.utilities();
    let mut tui = editor(&host, "cd child\nwrite saved\n", "a");
    tui.tick().unwrap();
    common::settled(&host, &mut tui);
    assert_eq!(rig.disk("child/saved"), b"one\nTwo\n");
    typed(&mut tui, ":pwd<CR>");
    assert!(said(&mut tui).ends_with("/child"));
}

#[test]
fn only_unknown_command_heads_receive_vim_words() {
    let rig = rig("init-unknown-names");
    let host = rig.utilities();
    let _tui =
        editor(&host, "set ic\n  nosuch argument\nvalue = missing\n", "a");
    assert_eq!(
        entries(&host),
        [
            (4, "init:2: E492: Not an editor command: nosuch argument".into()),
            (4, "init:3: unknown name: missing".into()),
        ]
    );
}

#[test]
fn startup_can_disable_pairs_for_plain_insertions() {
    let rig = rig("init-pairs-off");
    let host = rig.utilities();
    let pairs = reovim_plugin_pairs::boot();
    host.load("pairs", pairs.module, pairs.drivers).unwrap();
    let mut tui = editor(&host, "\"false\" | put /self/pairs/pairs\n", "a");
    typed(&mut tui, "i(");
    let ctx = host.own();
    let option = cell::resolve(&ctx, ROOT, "/self/pairs/pairs").unwrap();
    assert_eq!(ops::bytes(&ctx, option).unwrap(), b"false\n");
    typed(&mut tui, "<Esc>:w<CR>");
    common::settled(&host, &mut tui);
    assert_eq!(rig.disk("a"), b"(one\nTwo\n");
}

#[test]
fn leaving_from_init_uses_the_same_aliases() {
    for command in ["exit", "exi", "xa", "xal", "xall", "quit!"] {
        let rig = rig("leave-init");
        let host = rig.utilities();
        let (vim, mut tui) = held(&host, command);
        vim.hold_init(false);
        assert_eq!(tui.tick().unwrap(), Step::Quit(0), "{command}");
    }
}

#[test]
fn leaving_shell_escape_rejects_the_whole_init_or_source_unit() {
    let rig = rig("leave-shell-unit");
    let host = rig.utilities();
    let text = "cat a | put out\n!q\n";
    rig.file("commands", text.as_bytes());
    let mut tui = editor(&host, text, "a");
    let error = "E319: Sorry, the command is not available in this version";
    assert!(entries(&host).contains(&(4, format!("init:2: {error}"))));
    typed(&mut tui, ":source commands<CR>");
    assert!(said(&mut tui).ends_with(error));
    assert_eq!(rig.disk("out"), b"");
}
