//! A save yields its first frame and resumes keys only after completion.
#[path = "save/bindings.rs"]
mod bindings;
mod common;
#[path = "save/cuts.rs"]
mod cuts;
#[path = "save/leave.rs"]
mod leave;
#[path = "save/left.rs"]
mod left;
#[path = "save/no_room.rs"]
mod no_room;
#[path = "save/queued_quit.rs"]
mod queued_quit;
#[path = "save/refused.rs"]
mod refused;
#[path = "save/stop.rs"]
mod stop;
#[path = "save/undone.rs"]
mod undone;
#[path = "save/update.rs"]
mod update;

use std::rc::Rc;

use reovim_client::Host;
use reovim_client_api::{Key, open, saving};
use reovim_client_region::Region;
use reovim_client_tui::{Step, Tui};
use reovim_kernel_interface::Error;
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, SaveSource, lines, said, typed};
use reovim_sdk::{cell, decode, ops, walk::ROOT};

fn fixture(name: &str) -> (Rig, Rc<SaveSource>, Rc<Host>, Tui) {
    fixture_with_init(name, "")
}

fn fixture_with_init(
    name: &str,
    init: &str,
) -> (Rig, Rc<SaveSource>, Rc<Host>, Tui) {
    with_host(name, init, Rig::utilities)
}

fn with_host(
    name: &str,
    init: &str,
    make_host: fn(&Rig) -> Rc<Host>,
) -> (Rig, Rc<SaveSource>, Rc<Host>, Tui) {
    let (rig, source, host, tui, _) = with_editor(name, init, make_host);
    (rig, source, host, tui)
}

fn with_editor(
    name: &str,
    init: &str,
    make_host: fn(&Rig) -> Rc<Host>,
) -> (Rig, Rc<SaveSource>, Rc<Host>, Tui, Rc<Editor>) {
    let rig = Rig::new(name);
    let source = SaveSource::new(b"before\n");
    rig.load("controlled", source.booted()).unwrap();
    let host = make_host(&rig);
    let editor = Editor::with_init(init.into());
    let dev = reovim_client::dev::boot(
        &host,
        common::one(editor.clone()),
        rig.clipping(),
        "",
        None,
        None,
        "",
    )
    .unwrap();
    let minibuffer = reovim_plugin_minibuffer::boot();
    host.load("minibuffer", minibuffer.module, minibuffer.drivers).unwrap();
    let ctx = host.own();
    let target = cell::resolve(&ctx, ROOT, "/module/controlled/file").unwrap();
    Region::of(&ctx)
        .unwrap()
        .asks(
            &ctx,
            open::Ask {
                target,
                plugin: "vim".into(),
                name: "file".into(),
                line: 0,
                locator: String::new(),
            },
        )
        .unwrap();
    let mut tui = Tui::open(host.clone(), dev).unwrap();
    tui.tick().unwrap();
    (rig, source, host, tui, editor)
}

fn messages(host: &Host) -> String {
    let ctx = host.own();
    let rd = cell::resolve(&ctx, ROOT, "/self/vim/messages").unwrap();
    String::from_utf8(ops::bytes(&ctx, rd).unwrap()).unwrap()
}

fn saving(host: &Host) -> saving::State {
    let ctx = host.own();
    let rd = cell::resolve(&ctx, ROOT, "/self/vim/saving").unwrap();
    decode(&ops::bytes(&ctx, rd).unwrap()).unwrap()
}

#[test]
fn finish_write_follows_queued_switches_before_the_final_edit() {
    let (rig, source, host, mut tui) = fixture("finish-queued-switches");
    let _other = second(&rig, &host);
    typed(&mut tui, "ix<Esc>:w<CR>:b1<CR>:b0<CR>iz<Esc>");
    assert!(source.started());
    source.complete(Ok(()));
    reovim_rig::finish_write(&host, &mut tui);
    assert_eq!(lines(&mut tui)[0], "zxbefore");
    assert_eq!(source.bytes(), b"xbefore\n");
}

#[test]
fn a_save_completion_hands_its_unread_admitted_key_to_the_dirty_buffer() {
    let (rig, source, host, mut tui) = fixture("save-completion-handoff");
    let other = second(&rig, &host);
    typed(&mut tui, "x:b1<CR>:x<CR>");
    assert!(other.started());
    assert_eq!(said(&mut tui), "writing");
    other.complete(Ok(()));
    // This key is already in the keyboard when completion asks to show b0.
    tui.key(Key::Char('x')).unwrap();
    tui.tick().unwrap();
    assert_eq!(lines(&mut tui)[0], "fore");
    assert_eq!(source.bytes(), b"before\n");
    assert_eq!(other.bytes(), b"ysecond\n");
}

#[test]
fn finish_write_since_drains_a_batch_already_reset_by_a_handoff() {
    let (rig, source, host, mut tui) = fixture("finish-reset-switch");
    let _other = second(&rig, &host);
    let sequence = saving(&host).sequence;
    typed(&mut tui, "ix<Esc>:w<CR>:b1<CR>:b0<CR>iz<Esc>");
    source.complete(Ok(()));
    tui.tick().unwrap();
    assert_eq!(saving(&host).phase, "idle");
    assert!(saving(&host).sequence > sequence);
    reovim_rig::finish_write_since(&host, &mut tui, sequence);
    assert_eq!(lines(&mut tui)[0], "zxbefore");
    assert_eq!(source.bytes(), b"xbefore\n");
}

#[test]
fn an_idle_finish_write_does_not_advance_a_pending_switch() {
    let (rig, _source, host, mut tui) = fixture("finish-idle-switch");
    let _other = second(&rig, &host);
    let ctx = host.own();
    let current =
        cell::resolve(&ctx, ROOT, "/self/dev/windows/0/current").unwrap();
    let before = ops::bytes(&ctx, current).unwrap();
    let target = cell::resolve(&ctx, ROOT, "/module/second/file").unwrap();
    Region::of(&ctx).unwrap().opens(&ctx, target, "vim").unwrap();
    assert_eq!(reovim_rig::finish_write(&host, &mut tui), Step::Same);
    assert_eq!(ops::bytes(&ctx, current).unwrap(), before);
    assert_eq!(tui.tick().unwrap(), Step::Changed);
    assert_ne!(ops::bytes(&ctx, current).unwrap(), before);
}

#[test]
fn save_state_reports_jobs_without_advancing_them() {
    use reovim_kernel_interface::{Calls, Kind, Rights};
    let (_rig, source, host, mut tui) = fixture("save-state");
    assert_eq!(saving(&host), saving::State::default());
    let ctx = host.own();
    let rd = cell::resolve(&ctx, ROOT, "/self/vim/saving").unwrap();
    assert_eq!(ctx.open(rd, Rights::WRITE), Err(Error::Denied));
    let held = ops::watch(&ctx, rd).unwrap();
    let cursor = ops::since(&ctx, 0).unwrap().1;
    typed(&mut tui, "ix<Esc>:w<CR>");
    let state = saving(&host);
    assert_eq!(state.phase, "running");
    assert_eq!(state.sequence, 1);
    assert_eq!(state.error, "");
    let mut calls: &dyn Calls = &ctx;
    assert_eq!(saving::Call(&mut calls, held).state().unwrap(), state);
    assert!(source.started(), "reading the state does not finish a job");
    let (events, _) = ops::since(&ctx, cursor).unwrap();
    assert!(
        events.iter().any(|event| event.rd == rd && event.kind == Kind::Modify)
    );
    source.complete(Err(Error::Denied));
    tui.tick().unwrap();
    let failed = saving(&host);
    assert_eq!(failed.phase, "failed");
    assert_eq!(failed.sequence, 1);
    assert_eq!(failed.error, "E212: Can't open file for writing: Denied");
    typed(&mut tui, ":w<CR>");
    assert_eq!(saving(&host).sequence, 2);
    assert_eq!(saving(&host).phase, "running");
    source.complete(Ok(()));
    tui.tick().unwrap();
    let done = saving(&host);
    assert_eq!(done.sequence, 2);
    assert_eq!(done.phase, "done");
    assert_eq!(done.error, "");
    ops::close(&ctx, held).unwrap();
}

#[test]
fn save_shows_started_and_queues_edits_and_a_second_save_in_order() {
    let (_rig, source, host, mut tui) = fixture("save-queued");
    typed(&mut tui, "ix<Esc>:w<CR>");
    assert_eq!(said(&mut tui), "writing");
    assert_eq!(source.bytes(), b"before\n");
    let first = saving(&host).sequence;
    typed(&mut tui, "iy<Esc>:w<CR>");
    assert_eq!(lines(&mut tui)[..1], ["xbefore"]);
    assert_eq!(said(&mut tui), "writing");
    source.complete(Ok(()));
    tui.tick().unwrap();
    assert_eq!(lines(&mut tui)[..1], ["yxbefore"]);
    assert_eq!(said(&mut tui), "writing", "the second write started");
    assert_eq!(saving(&host).sequence, first + 1);
    assert_eq!(source.bytes(), b"xbefore\n");
    source.complete(Ok(()));
    tui.tick().unwrap();
    assert_eq!(said(&mut tui), "written");
    assert_eq!(source.bytes(), b"yxbefore\n");
    assert_eq!(typed(&mut tui, ":q<CR>"), Step::Quit(0));
}

#[test]
fn write_quit_and_zz_stay_until_durable_success() {
    for (name, keys) in [("save-wq", ":wq<CR>"), ("save-zz", "ZZ")] {
        let (_rig, source, _host, mut tui) = fixture(name);
        typed(&mut tui, "ix<Esc>");
        assert_eq!(typed(&mut tui, keys), Step::Changed);
        assert_eq!(said(&mut tui), "writing");
        assert_eq!(source.bytes(), b"before\n");
        assert_ne!(tui.tick().unwrap(), Step::Quit(0));
        source.complete(Ok(()));
        assert_eq!(tui.tick().unwrap(), Step::Quit(0));
        assert_eq!(source.bytes(), b"xbefore\n");
    }
}

#[test]
fn failed_write_quit_reports_the_error_and_keeps_the_modified_buffer() {
    let (_rig, source, _host, mut tui) = fixture("save-error");
    typed(&mut tui, "ix<Esc>:wq<CR>");
    source.complete(Err(Error::Denied));
    assert_ne!(tui.tick().unwrap(), Step::Quit(0));
    assert_eq!(said(&mut tui), "E212: Can't open file for writing: Denied");
    assert_eq!(lines(&mut tui)[..1], ["xbefore"]);
    assert_eq!(source.bytes(), b"before\n");
    assert_ne!(typed(&mut tui, ":q<CR>"), Step::Quit(0));
    assert!(said(&mut tui).starts_with("E37:"));
}

fn second(rig: &Rig, host: &Host) -> Rc<SaveSource> {
    file(rig, host, "second")
}

/// One more open file, with a `y` typed before its text.
fn file(rig: &Rig, host: &Host, name: &str) -> Rc<SaveSource> {
    use reovim_client_api::buffers;
    use reovim_kernel_interface::{Calls, Rights};
    use reovim_text_api::text;
    let source = SaveSource::new(format!("{name}\n").as_bytes());
    rig.load(name, source.booted()).unwrap();
    let ctx = host.own();
    let mut caller = &ctx as &dyn Calls;
    let list = cell::resolve(&ctx, ROOT, "/self/dev/buffers").unwrap();
    let held = ctx.open(list, Rights::WRITE).unwrap();
    let path = format!("/module/{name}/file");
    let over = cell::resolve(&ctx, ROOT, &path).unwrap();
    let draft = buffers::Call(&mut caller, held).open(over).unwrap();
    reovim_sdk::ops::close(&ctx, held).unwrap();
    let h = ctx.open(draft, Rights::WRITE).unwrap();
    text::Call(&mut caller, h)
        .replace(text::Edit { at: 0, len: 0, text: "y".into() })
        .unwrap();
    reovim_sdk::ops::close(&ctx, h).unwrap();
    source
}

#[test]
fn a_range_write_queues_edits_and_never_publishes_the_buffer() {
    let (_rig, source, _host, mut tui) = fixture("save-range");
    typed(&mut tui, "ix<Esc>:1w!<CR>");
    assert_eq!(said(&mut tui), "writing");
    typed(&mut tui, "iy<Esc>");
    assert_eq!(lines(&mut tui)[..1], ["xbefore"]);
    source.complete(Ok(()));
    tui.tick().unwrap();
    assert_eq!(source.bytes(), b"xbefore\n");
    assert_eq!(lines(&mut tui)[..1], ["yxbefore"]);
    assert_ne!(typed(&mut tui, ":q<CR>"), Step::Quit(0));
    assert!(said(&mut tui).starts_with("E37:"));
}

#[test]
fn a_failed_range_write_retains_the_disk_and_modified_buffer() {
    let (_rig, source, _host, mut tui) = fixture("save-range-failed");
    typed(&mut tui, "ix<Esc>:1w!<CR>");
    source.complete(Err(Error::Denied));
    tui.tick().unwrap();
    assert_eq!(said(&mut tui), "E212: Can't open file for writing: Denied");
    assert_eq!(source.bytes(), b"before\n");
    assert_ne!(typed(&mut tui, ":q<CR>"), Step::Quit(0));
    assert!(said(&mut tui).starts_with("E37:"));
}

#[test]
fn write_all_sequences_jobs_and_releases_queued_edits_after_the_last() {
    let (rig, source, host, mut tui) = fixture("save-all");
    let other = second(&rig, &host);
    typed(&mut tui, "ix<Esc>:wall<CR>");
    assert!(source.started());
    assert!(!other.started());
    let batch = saving(&host);
    assert_eq!(batch.phase, "running");
    typed(&mut tui, "iz<Esc>");
    assert_eq!(lines(&mut tui)[..1], ["xbefore"]);
    source.complete(Ok(()));
    tui.tick().unwrap();
    assert!(other.started());
    assert_eq!(saving(&host), batch);
    assert_eq!(lines(&mut tui)[..1], ["xbefore"]);
    assert_eq!(source.bytes(), b"xbefore\n");
    other.complete(Ok(()));
    tui.tick().unwrap();
    assert_eq!(other.bytes(), b"ysecond\n");
    assert_eq!(saving(&host).sequence, batch.sequence);
    assert_eq!(saving(&host).phase, "done");
    assert_eq!(lines(&mut tui)[..1], ["zxbefore"]);
    assert_ne!(typed(&mut tui, ":q<CR>"), Step::Quit(0));
}

#[test]
fn write_all_keeps_a_job_failure_while_finishing_later_writes() {
    let (rig, source, host, mut tui) = fixture("save-all-failed");
    let other = second(&rig, &host);
    typed(&mut tui, "ix<Esc>:wall<CR>");
    source.complete(Err(Error::Busy));
    tui.tick().unwrap();
    assert!(other.started());
    assert_eq!(saving(&host).phase, "running");
    other.complete(Ok(()));
    tui.tick().unwrap();
    assert!(said(&mut tui).contains("Busy"));
    assert_eq!(saving(&host).phase, "failed");
    assert_eq!(other.bytes(), b"ysecond\n");
    assert_eq!(source.bytes(), b"before\n");
    assert_ne!(typed(&mut tui, ":q<CR>"), Step::Quit(0));
}

#[test]
fn write_quit_all_requires_every_job_to_complete_durably() {
    let (rig, source, host, mut tui) = fixture("save-quit-all");
    let other = second(&rig, &host);
    assert_eq!(typed(&mut tui, "ix<Esc>:wqa<CR>"), Step::Changed);
    typed(&mut tui, "iz<Esc>");
    assert_eq!(lines(&mut tui)[..1], ["xbefore"]);
    source.complete(Ok(()));
    assert_ne!(tui.tick().unwrap(), Step::Quit(0));
    assert!(other.started());
    assert_eq!(other.bytes(), b"second\n");
    other.complete(Ok(()));
    assert_eq!(tui.tick().unwrap(), Step::Quit(0));
    assert_eq!(source.bytes(), b"xbefore\n");
    assert_eq!(other.bytes(), b"ysecond\n");
}

#[test]
fn write_quit_all_does_not_quit_when_a_later_job_fails() {
    let (rig, source, host, mut tui) = fixture("save-quit-all-failed");
    let other = second(&rig, &host);
    typed(&mut tui, "ix<Esc>:wqa<CR>");
    source.complete(Ok(()));
    tui.tick().unwrap();
    other.complete(Err(Error::Denied));
    assert_ne!(tui.tick().unwrap(), Step::Quit(0));
    assert_eq!(said(&mut tui), "E212: Can't open file for writing: Denied");
    assert_eq!(source.bytes(), b"xbefore\n");
    assert_eq!(other.bytes(), b"second\n");
    assert_ne!(typed(&mut tui, ":qa<CR>"), Step::Quit(0));
}

#[test]
fn global_writes_resume_the_selected_lines_before_releasing_keys() {
    let (_rig, source, host, mut tui) = fixture("save-global");
    typed(&mut tui, "A<CR>again<Esc>:g/./w<CR>");
    let first = saving(&host);
    assert_eq!(first.phase, "running");
    assert!(source.started());
    typed(&mut tui, "ix<Esc>");
    source.complete(Ok(()));
    tui.tick().unwrap();
    assert!(source.started(), "the second selected line starts its write");
    assert_eq!(saving(&host), first);
    assert_eq!(lines(&mut tui)[..2], ["before", "again"]);
    source.complete(Ok(()));
    tui.tick().unwrap();
    assert_eq!(source.bytes(), b"before\nagain\n");
    assert_eq!(saving(&host).phase, "done");
    assert_eq!(saving(&host).sequence, first.sequence);
    assert_eq!(lines(&mut tui)[..2], ["before", "xagain"]);
    typed(&mut tui, ":g/./d<CR>");
    assert!(!said(&mut tui).starts_with("E147:"));
}

#[test]
fn a_failed_global_write_retires_the_selection_and_keeps_edits() {
    let (_rig, source, _host, mut tui) = fixture("save-global-failed");
    typed(&mut tui, "A<CR>again<Esc>:g/./w<CR>");
    source.complete(Err(Error::Denied));
    tui.tick().unwrap();
    assert_eq!(said(&mut tui), "E212: Can't open file for writing: Denied");
    assert_eq!(source.bytes(), b"before\n");
    assert_eq!(lines(&mut tui)[..2], ["before", "again"]);
    typed(&mut tui, ":g/./d<CR>");
    assert!(!said(&mut tui).starts_with("E147:"));
    assert_eq!(lines(&mut tui)[..1], [""]);
}

#[test]
fn write_quit_rechecks_edits_that_arrived_after_its_snapshot() {
    use reovim_client_api::window;
    use reovim_kernel_interface::{Calls, Rights};
    use reovim_sdk::{decode, ops};
    use reovim_text_api::{history, text};
    let (_rig, source, host, mut tui) = fixture("save-quit-new-head");
    typed(&mut tui, "ix<Esc>:wq<CR>");
    let ctx = host.own();
    let view = cell::resolve(&ctx, ROOT, "/self/vim/view").unwrap();
    let view: window::View = decode(&ops::bytes(&ctx, view).unwrap()).unwrap();
    let h = ctx.open(view.over, Rights::READ.union(Rights::WRITE)).unwrap();
    let mut caller = &ctx as &dyn Calls;
    text::Call(&mut caller, h)
        .replace(text::Edit { at: 0, len: 0, text: "later ".into() })
        .unwrap();
    source.complete(Ok(()));
    assert_ne!(tui.tick().unwrap(), Step::Quit(0));
    assert!(said(&mut tui).starts_with("E37:"));
    assert_eq!(source.bytes(), b"xbefore\n");
    assert_eq!(ops::bytes(&ctx, view.over).unwrap(), b"later xbefore\n");
    let tree = history::Call(&mut caller, h).tree().unwrap();
    assert_ne!(tree.head, tree.published);
    ops::close(&ctx, h).unwrap();
}

#[test]
fn keys_released_after_a_save_still_pair_and_step_over() {
    let (_rig, source, host, mut tui) = fixture("save-queued-pairs");
    let pairs = reovim_plugin_pairs::boot();
    host.load("pairs", pairs.module, pairs.drivers).unwrap();
    typed(&mut tui, "ix<Esc>:w<CR>");
    assert_eq!(said(&mut tui), "writing");
    typed(&mut tui, "i(");
    assert_eq!(lines(&mut tui)[..1], ["xbefore"]);
    source.complete(Ok(()));
    tui.tick().unwrap();
    assert_eq!(source.bytes(), b"xbefore\n");
    assert_eq!(lines(&mut tui)[..1], ["()xbefore"]);
    typed(&mut tui, ")");
    assert_eq!(lines(&mut tui)[..1], ["()xbefore"]);
    typed(&mut tui, "<Esc>u");
    assert_eq!(lines(&mut tui)[..1], ["xbefore"]);
}

#[test]
fn startup_saves_remain_running_after_the_message_is_restored() {
    let (_rig, source, host, mut tui) =
        fixture_with_init("save-init-state", "write\n");
    assert!(source.started());
    assert_ne!(said(&mut tui), "writing");
    let running = saving(&host);
    assert_eq!(running.phase, "running");
    source.complete(Ok(()));
    reovim_rig::finish_write(&host, &mut tui);
    let done = saving(&host);
    assert_eq!(done.sequence, running.sequence);
    assert_eq!(done.phase, "done");
    assert_eq!(source.bytes(), b"before\n");
}
