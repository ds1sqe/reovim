//! Existing command, CLI and REPL journeys publish notices once.

use std::cell::Cell;
use std::rc::Rc;

use reovim_client::dev::{self, Clip, Table, Want};
use reovim_client::{Host, Rvm};
use reovim_client_tui::Tui;
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, frame, typed};
use reovim_sdk::{cell, ops, walk::ROOT};

thread_local! { static NOW: Cell<u64> = const { Cell::new(1_000_000_000) }; }
fn clock() -> u64 {
    NOW.get()
}

fn scene(name: &str, notifications: bool) -> (Rig, Rc<Host>, Rc<Editor>, Tui) {
    NOW.set(1_000_000_000);
    let rig = Rig::new(name);
    rig.file("one", b"first\n");
    let host = Rc::new(Host::over(rig.client(), clock));
    reovim_client::bin::boot(&host, Rvm::none()).unwrap();
    let plugin = reovim_plugin_fipe::boot();
    host.load("fipe", plugin.module, plugin.drivers).unwrap();
    let plugin = reovim_plugin_notebook::boot();
    host.load("notebook", plugin.module, plugin.drivers).unwrap();
    let editor = Editor::new();
    let vim = editor.clone();
    let table: Table = Box::new(move |want| match want {
        Want::Named("cli") => Some(("cli".into(), reovim_plugin_cli::boot())),
        _ => Some(("vim".into(), vim.booted())),
    });
    let dev = dev::boot(&host, table, Clip::none(), "", Some("one"), None, "")
        .unwrap();
    for (name, plugin) in [
        ("minibuffer", reovim_plugin_minibuffer::boot()),
        ("statusline", reovim_plugin_statusline::boot()),
        ("bufferline", reovim_plugin_bufferline::boot()),
    ] {
        host.load(name, plugin.module, plugin.drivers).unwrap();
    }
    if notifications {
        let plugin = reovim_plugin_notifications::boot();
        host.load("notifications", plugin.module, plugin.drivers).unwrap();
    }
    let mut tui = Tui::open(host.clone(), dev).unwrap();
    frame(&mut tui);
    // The turn that an editor takes after its first frame.
    tui.tick().unwrap();
    (rig, host, editor, tui)
}
fn history(host: &Host) -> String {
    let ctx = host.own();
    let rd = cell::resolve(&ctx, ROOT, "/self/notifications/history").unwrap();
    String::from_utf8(ops::bytes(&ctx, rd).unwrap()).unwrap()
}

#[test]
fn repeated_vim_refusals_publish_once_each_and_do_not_return_after_fade() {
    let (_rig, host, _editor, mut tui) = scene("notify-vim", true);
    let origin = frame(&mut tui).cursor;
    typed(&mut tui, ":missing<CR>:missing<CR>");
    let notices = history(&host);
    assert_eq!(
        notices.matches("E492: Not an editor command: missing").count(),
        2,
        "{notices}"
    );
    assert!(frame(&mut tui).status.contains("E492:"));
    NOW.set(4_000_000_000);
    tui.tick().unwrap();
    let faded = frame(&mut tui);
    assert!(!faded.status.contains("E492:"));
    assert!(faded.status.starts_with("one  1:1"));
    assert_eq!(faded.cursor, origin);
    assert_eq!(history(&host), notices);
}

#[test]
fn messages_lists_history_without_appending_its_own_listing() {
    let (_rig, host, editor, mut tui) = scene("notify-history", true);
    typed(&mut tui, ":missing<CR>");
    let notices = history(&host);
    typed(&mut tui, ":messages<CR>");
    assert!(editor.message().contains("E492:"));
    assert!(editor.message().contains("vim [err]"), "{}", editor.message());
    assert_eq!(history(&host), notices);
    typed(&mut tui, ":mes<CR>");
    assert_eq!(history(&host), notices);
}

#[test]
fn hosts_without_notifications_retain_the_transient_message_fallback() {
    let (_rig, _host, _editor, mut tui) = scene("notify-fallback", false);
    typed(&mut tui, ":missing<CR>");
    assert!(frame(&mut tui).status.contains("E492:"));
    NOW.set(4_000_000_000);
    tui.tick().unwrap();
    assert!(frame(&mut tui).status.contains("E492:"));
}

#[test]
fn focused_minibuffer_stays_below_the_notification() {
    let (_rig, _host, _editor, mut tui) = scene("notify-prompt", true);
    typed(&mut tui, ":missing<CR>:set ");
    let shown = frame(&mut tui);
    assert!(shown.lines[22].contains("E492:"));
    assert_eq!(shown.lines[23], ":set ");
    assert_eq!(shown.cursor, (23, 5));
    let tiny = tui.frame(20, 2).unwrap();
    assert_eq!(tiny.lines, ["first", ":set "]);
    assert_eq!(tiny.cursor, (1, 5));
}

#[test]
fn cli_output_and_repl_faults_reach_the_declared_streams() {
    let (_rig, host, _editor, mut tui) = scene("notify-cli-repl", true);
    typed(&mut tui, ":cli<CR>pwd<CR>");
    let notices = history(&host);
    assert!(notices.contains("cli [info] /module/fs/root"), "{notices}");
    assert_eq!(frame(&mut tui).status, "/module/fs/root");
    typed(&mut tui, "<C-d>:FipeRepl<CR>missing<CR>");
    let notices = history(&host);
    assert!(notices.contains("vim [err]"), "{notices}");
    assert!(notices.contains("unknown name"), "{notices}");
}

#[test]
fn large_history_returns_full_command_output_with_a_bounded_view_word() {
    let (_rig, host, editor, mut tui) = scene("notify-large-history", true);
    let ctx = host.own();
    let log = cell::resolve(&ctx, ROOT, "/sys/log").unwrap();
    for n in 0..20 {
        let text = format!("<4>entry-{n} {}", "界".repeat(1000));
        ops::put(&ctx, log, text.into_bytes()).unwrap();
        tui.tick().unwrap();
    }
    let retained = history(&host);
    assert!(retained.contains("entry-0 "));
    assert!(retained.contains("entry-19 "));
    typed(&mut tui, ":messages<CR>");
    assert_eq!(editor.text().trim_end(), retained.trim_end());
    let rd = cell::resolve(&ctx, ROOT, "/self/dev/windows/0/current").unwrap();
    let view: reovim_client_api::window::View =
        reovim_sdk::decode(&ops::bytes(&ctx, rd).unwrap()).unwrap();
    assert!(view.status.len() <= 4096, "declared View word bound");
    let result = reovim_rig::bins::line(&ctx, "/self/vim", "messages").unwrap();
    assert_eq!(result.tier, 0);
    assert_eq!(
        String::from_utf8(result.output).unwrap().trim_end(),
        retained.trim_end()
    );
    assert_eq!(history(&host), retained);
}

#[test]
fn a_binding_reports_the_count_and_keeps_its_later_lines_in_messages() {
    let (rig, host, editor, mut tui) = scene("notify-bound", true);
    rig.file("other", b"");
    rig.file("third", b"");
    typed(&mut tui, ":e other<CR>:e third<CR>:bind z buffers<CR>z");
    let status = frame(&mut tui).status;
    assert_eq!(status.split_once("    ").unwrap().1, "one  (+2 lines)");
    assert_eq!(editor.text(), "");
    let retained = history(&host);
    assert!(retained.lines().any(|row| row.ends_with("#  other")));
    assert!(retained.lines().any(|row| row.ends_with("%  third")));
    typed(&mut tui, ":messages<CR>");
    assert_eq!(editor.text().trim_end(), retained.trim_end());
    assert_eq!(history(&host), retained);
}

#[test]
fn a_bound_list_counts_every_line_before_history_truncation() {
    let (_rig, host, editor, mut tui) = scene("notify-bound-long", true);
    let help =
        reovim_rig::bins::line(&host.own(), "/self/vim", "help").unwrap();
    let help = String::from_utf8(help.output).unwrap();
    let mut lines = help.lines();
    let first = lines.next().unwrap();
    let expected = format!("{first}  (+{} lines)", lines.count());
    typed(&mut tui, ":bind z help<CR>z");
    assert_eq!(tui.frame(160, 24).unwrap().status, expected);
    typed(&mut tui, ":messages<CR>");
    assert!(editor.text().ends_with(" [truncated]\n"), "{}", editor.text());
    assert_eq!(editor.text().trim_end(), history(&host).trim_end());
}

#[test]
fn typed_listings_show_the_focused_window_name_without_a_notice() {
    let (rig, host, editor, mut tui) = scene("notify-listing", true);
    rig.file("other", b"other\n");
    typed(&mut tui, ":e other<CR>");
    NOW.set(4_000_000_000);
    tui.tick().unwrap();
    let before = history(&host);
    typed(&mut tui, ":buffers<CR>");
    let shown = frame(&mut tui);
    assert!(editor.text().lines().any(|row| row.ends_with("other")));
    assert!(
        shown.status.starts_with(":buffers  1:1  [readonly]"),
        "{}",
        shown.status
    );
    assert_eq!(shown.lines[0].trim_end(), "one  other  *:buffers");
    assert_eq!(history(&host), before);
}
