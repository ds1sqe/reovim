//! Captured startup lines use the same command path as typed lines.

mod common;

use std::rc::Rc;

use common::one;
use reovim_client::Host;
use reovim_client::dev::{Clip, Table, Want};
use reovim_client_api::Key;
use reovim_client_tui::Tui;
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

#[test]
fn startup_keys_wait_for_default_modified_enter_bindings() {
    for key in [Key::ShiftEnter, Key::CtrlEnter] {
        for insert in [false, true] {
            startup_key(key, insert);
        }
    }
}

fn startup_key(key: Key, insert: bool) {
    let rig = rig("init-deferred-key");
    rig.file("note.fipe", b"1 + 1\n");
    let host = rig.utilities();
    let notebook = reovim_plugin_notebook::boot();
    host.load("notebook", notebook.module, notebook.drivers).unwrap();
    let vim = Editor::deferred();
    let mut tui = opened(
        &host,
        one(vim.clone()),
        Clip::none(),
        "",
        Some("note.fipe"),
        None,
    )
    .unwrap();
    tui.frame(80, 24).unwrap();
    if insert {
        tui.key(Key::Char('i')).unwrap();
    }
    tui.key(key).unwrap();
    assert_eq!(lines(&mut tui), ["1 + 1"]);
    assert_eq!(vim.text(), "1 + 1\n");
    vim.initialize(&host.own()).unwrap();
    tui.tick().unwrap();
    assert_eq!(lines(&mut tui), ["1 + 1", "2"]);
    assert_eq!(vim.text(), "1 + 1\n");
}

#[test]
fn deferred_keys_stay_fenced_when_the_executor_is_missing() {
    let rig = rig("init-deferred-no-executor");
    let host = rig.host();
    let vim = Editor::deferred();
    let mut tui =
        opened(&host, one(vim.clone()), Clip::none(), "", Some("a"), None)
            .unwrap();
    tui.key(Key::Char('x')).unwrap();
    assert_eq!(
        vim.initialize(&host.own()),
        Err(reovim_kernel_interface::Error::Unsupported)
    );
    assert_eq!(lines(&mut tui), ["one", "Two"]);
    let fipe = reovim_plugin_fipe::boot();
    host.load("fipe", fipe.module, fipe.drivers).unwrap();
    vim.initialize(&host.own()).unwrap();
    tui.tick().unwrap();
    assert_eq!(lines(&mut tui), ["ne", "Two"]);
}

#[test]
fn failed_defaults_do_not_release_startup_keys() {
    let rig = rig("init-deferred-failure");
    let host = rig.utilities();
    let ctx = host.own();
    let budget = cell::resolve(&ctx, ROOT, "/self/fipe/budget").unwrap();
    ops::put(&ctx, budget, b"0".to_vec()).unwrap();
    let vim = Editor::deferred();
    let mut tui =
        opened(&host, one(vim.clone()), Clip::none(), "", Some("a"), None)
            .unwrap();
    tui.key(Key::Char('x')).unwrap();
    for _ in 0..2 {
        assert_eq!(
            vim.initialize(&ctx),
            Err(reovim_kernel_interface::Error::Invalid)
        );
        assert_eq!(lines(&mut tui), ["one", "Two"]);
    }
    ops::put(&ctx, budget, b"1000000".to_vec()).unwrap();
    vim.initialize(&ctx).unwrap();
    tui.tick().unwrap();
    assert_eq!(lines(&mut tui), ["ne", "Two"]);
}

#[test]
fn the_lines_run_once_across_a_second_start() {
    let rig = rig("init-once");
    let mut tui = editor(&rig.utilities(), "cat a | append out\n", "a");
    assert_eq!(rig.disk("out"), b"one\nTwo\n");
    typed(&mut tui, ":e b<CR>");
    tui.tick().unwrap();
    assert_eq!(lines(&mut tui), ["other"]);
    assert_eq!(rig.disk("out"), b"one\nTwo\n");
}

#[test]
fn blank_and_hash_lines_are_skipped() {
    let rig = rig("init-blank");
    let host = rig.utilities();
    let mut tui = editor(&host, "\n# x\n  \n", "a");
    assert_eq!(entries(&host), [] as [(u8, String); 0]);
    assert_eq!(lines(&mut tui), ["one", "Two"]);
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
    assert_eq!(lines(&mut tui), ["one", "Two"]);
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
    assert_eq!(lines(&mut tui), ["one", "wo"]);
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
    assert!(
        diagnostics
            .iter()
            .any(|(_, text)| text
                == "init:2: left; the lines after it were not run"),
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
    assert_eq!(rig.disk("a"), b"one\nwo\n");
}

#[test]
fn set_runs_as_typed() {
    let rig = rig("init-set");
    let mut tui = editor(&rig.searching(None), "set ic scs\n", "a");
    typed(&mut tui, "/two<CR>x");
    assert_eq!(lines(&mut tui), ["one", "wo"]);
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
    assert_eq!(lines(&mut tui), ["one", "Two"]);
    tui.tick().unwrap();
    assert_eq!(lines(&mut tui), ["other"]);
}

#[test]
fn deferred_defaults_wait_for_the_first_vim_region() {
    let rig = rig("init-deferred-directory");
    let host = rig.utilities();
    let a = cell::resolve(&host.own(), ROOT, "/module/fs/root/a").unwrap();
    let vim = Editor::deferred();
    let held = vim.clone();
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
        Want::Cell => Some(("vim".into(), held.booted())),
        Want::Named(_) => None,
    });
    let mut tui =
        opened(&host, table, Clip::none(), "", Some("."), None).unwrap();
    tui.frame(80, 24).unwrap();
    vim.initialize(&host.own()).unwrap();
    typed(&mut tui, "l");
    assert_eq!(lines(&mut tui), ["one", "Two"]);
    tui.key(Key::Char('x')).unwrap();
    assert_eq!(lines(&mut tui), ["one", "Two"]);
    vim.initialize(&host.own()).unwrap();
    tui.tick().unwrap();
    assert_eq!(lines(&mut tui), ["ne", "Two"]);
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
            diagnostics.iter().any(|(_, text)| text
                == "init:1: left; the lines after it were not run"),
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
    assert_eq!(lines(&mut tui), ["one", "wo"]);
    assert_eq!(
        entries(&host),
        [(4, "init:1: E518: Unknown option: nosuch".into())]
    );
}

#[test]
fn adjacent_global_lines_are_independent_undo_steps() {
    let rig = rig("init-global-steps");
    let mut tui = editor(&rig.utilities(), "g/one/s//a/\ng/a/s//b/\n", "c");
    assert_eq!(lines(&mut tui), ["b", "Two", "b"]);
    typed(&mut tui, "u");
    assert_eq!(lines(&mut tui), ["a", "Two", "a"]);
    typed(&mut tui, "u");
    assert_eq!(lines(&mut tui), ["one", "Two", "one"]);
}

#[test]
fn changing_directory_affects_later_vim_commands_in_the_unit() {
    let rig = rig("init-cwd");
    std::fs::create_dir(rig.dir().join("child")).unwrap();
    let host = rig.utilities();
    let mut tui = editor(&host, "cd child\nwrite saved\n", "a");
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
