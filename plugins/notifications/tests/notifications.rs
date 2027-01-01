//! Sources, history and expiry through public Client contracts.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use reovim_client::Host;
use reovim_client::dev::{self, Clip};
use reovim_client_api::chrome::notification;
use reovim_client_api::{NONE, window};
use reovim_client_region::messages::Stream;
use reovim_client_tui::{Step, Tui};
use reovim_kernel_interface::{
    Booted, Calls, Driver, Error, Kind, Module, ModuleId, Rd, Reply, Rights,
};
use reovim_rig::{Rig, Stub};
use reovim_sdk::{cell, decode, ops, walk::ROOT};

thread_local! { static NOW: Cell<u64> = const { Cell::new(1_000_000_000) }; }
fn clock() -> u64 {
    NOW.get()
}

#[derive(Default)]
struct Emitter(Stream, Cell<bool>, bool);
impl Module for Emitter {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let root = if self.2 {
            let parent = cell::resolve(ctx, ROOT, "/self")?;
            let rd = ctx.register(
                reovim_kernel_interface::DriverId(0),
                parent,
                Some("exported"),
            )?;
            ctx.report(rd, reovim_kernel_interface::Flags::CONTAINER, &[])?;
            rd
        } else {
            home
        };
        self.0.start(ctx, root).map(|_| ())
    }
}
impl Driver for Emitter {
    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }
    fn read(
        &self,
        ctx: &dyn Calls,
        rd: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        if self.1.get() {
            let history =
                cell::resolve(ctx, ROOT, "/self/notifications/history")
                    .unwrap();
            assert_eq!(ops::bytes(ctx, history), Err(Error::Busy));
            return Reply::ok(vec![0]);
        }
        self.0.read(Rd(rd), at, len).unwrap_or(Err(Error::Unsupported)).into()
    }
}
struct Scene {
    rig: Rig,
    host: Rc<Host>,
    emitter: Rc<Emitter>,
    id: ModuleId,
    tui: Tui,
}
impl Scene {
    fn new(name: &str) -> Self {
        Self::over(Rig::new(name))
    }
    fn over(rig: Rig) -> Self {
        let seen = Rc::new(RefCell::new(Vec::new()));
        let table: dev::Table = Box::new(move |_| {
            Some(("test".into(), Stub::booted(&seen, "steady")))
        });
        Self::using(rig, table)
    }
    fn vim(name: &str) -> Self {
        let editor = reovim_plugin_vim_host::Editor::new();
        let table: dev::Table =
            Box::new(move |_| Some(("vim".into(), editor.booted())));
        Self::using(Rig::new(name), table)
    }
    fn using(rig: Rig, table: dev::Table) -> Self {
        NOW.set(1_000_000_000);
        rig.file("one", b"first\n");
        let host = Rc::new(Host::over(rig.client(), clock));
        let dev =
            dev::boot(&host, table, Clip::none(), "", Some("one"), None, "")
                .unwrap();
        let emitter = Rc::new(Emitter::default());
        let id = host
            .load("emitter", emitter.clone(), vec![emitter.clone()])
            .unwrap();
        let plugin = reovim_plugin_notifications::boot();
        host.load("notifications", plugin.module, plugin.drivers).unwrap();
        let mut tui = Tui::open(host.clone(), dev).unwrap();
        tui.frame(80, 24).unwrap();
        // The turn that an editor takes after its first frame.
        tui.tick().unwrap();
        Self { rig, host, emitter, id, tui }
    }
    fn emit(&self, level: u8, text: &str) {
        self.emitter.0.push(&self.host.calls(self.id), level, text).unwrap();
    }
    fn text(&self, path: &str) -> String {
        let ctx = self.host.own();
        let rd = cell::resolve(&ctx, ROOT, path).unwrap();
        String::from_utf8(ops::bytes(&ctx, rd).unwrap()).unwrap()
    }
    fn history(&self) -> String {
        self.text("/self/notifications/history")
    }
    fn deadline(&self) -> u64 {
        let own = self.host.own();
        let mut ctx: &dyn Calls = &own;
        let rd =
            cell::resolve(ctx, ROOT, "/self/dev/regions/notification/view")
                .unwrap();
        let h = ctx.open(rd, Rights::READ).unwrap();
        let answer = notification::Call(&mut ctx, h).deadline().unwrap();
        ops::close(ctx, h).unwrap();
        answer
    }
}

#[test]
fn latest_replaces_repeated_text_remains_distinct_and_history_survives() {
    let mut s = Scene::new("notification-latest");
    s.emit(6, "first");
    s.emit(3, "latest");
    s.emit(3, "latest");
    s.tui.tick().unwrap();
    assert_eq!(s.tui.frame(80, 24).unwrap().status, "latest");
    let history = s.history();
    assert!(history.contains("emitter [info] first\n"));
    assert_eq!(history.matches("emitter [err] latest\n").count(), 2);
    s.host.unload("emitter").unwrap();
    s.tui.tick().unwrap();
    NOW.set(4_000_000_000);
    s.tui.tick().unwrap();
    assert!(s.tui.frame(80, 24).unwrap().status.contains("steady"));
    assert_eq!(s.history(), history);
    assert_eq!(s.deadline(), 0);
}

#[test]
fn expiry_with_no_other_activity_repaints_at_the_deadline_without_wire() {
    let mut s = Scene::new("notification-deadline");
    s.emit(4, "warning");
    s.tui.tick().unwrap();
    s.tui.frame(80, 24).unwrap();
    s.tui.tick().unwrap();
    s.tui.tick().unwrap();
    let until = s.deadline();
    assert_eq!(until, clock() + 3_000_000_000);
    NOW.set(until - 10_000_000);
    assert_eq!(s.tui.wait_ms(20).unwrap(), 10);
    let before = s.rig.sent();
    assert_eq!(s.tui.tick().unwrap(), Step::Same);
    let idle = s.rig.sent() - before;
    NOW.set(until);
    assert_eq!(s.tui.wait_ms(20).unwrap(), 0);
    let before = s.rig.sent();
    assert_eq!(s.tui.tick().unwrap(), Step::Changed);
    assert_eq!(
        s.rig.sent() - before,
        idle,
        "expiry adds no wire message to the ordinary idle drain"
    );
    assert!(s.tui.frame(80, 24).unwrap().status.contains("steady"));
    assert_eq!(s.tui.wait_ms(20).unwrap(), 20);
}

#[test]
fn log_warns_once_filters_info_and_retains_the_warning_after_fade() {
    let mut s = Scene::new("notification-log");
    let ctx = s.host.own();
    let log = cell::resolve(&ctx, ROOT, "/sys/log").unwrap();
    ops::put(&ctx, log, b"<6>quiet info".to_vec()).unwrap();
    ops::put(&ctx, log, b"<4>missing parser".to_vec()).unwrap();
    s.tui.tick().unwrap();
    assert_eq!(s.tui.frame(80, 24).unwrap().status, "missing parser");
    s.tui.tick().unwrap();
    NOW.set(s.deadline());
    s.tui.tick().unwrap();
    s.tui.tick().unwrap();
    let history = s.history();
    assert!(!history.contains("quiet info"));
    assert_eq!(history.matches("missing parser").count(), 1);
    assert!(s.tui.frame(80, 24).unwrap().status.contains("steady"));
}

#[test]
fn trimmed_streams_report_the_lost_sequences_and_history_evicts_oldest() {
    let mut s = Scene::new("notification-gap");
    for n in 0..130 {
        s.emit(6, &format!("entry-{n}"));
    }
    s.tui.tick().unwrap();
    let history = s.history();
    assert!(history.contains("messages 1..2 were lost"));
    assert!(history.contains("entry-2\n"));
    assert!(history.contains("entry-129\n"));
    for n in 130..400 {
        s.emit(6, &format!("entry-{n}"));
        s.tui.tick().unwrap();
    }
    let history = s.history();
    assert!(!history.contains("entry-143\n"));
    assert!(history.starts_with("emitter [info] entry-144\n"));
    assert!(history.ends_with("emitter [info] entry-399\n"));
    assert_eq!(history.lines().count(), 256, "named history bound");
}

#[test]
fn notification_uses_no_idle_row_and_tiny_heights_preserve_editing() {
    let mut s = Scene::new("notification-tiny");
    let original = s.tui.frame(20, 3).unwrap();
    s.emit(6, "notice");
    s.tui.tick().unwrap();
    let visible = s.tui.frame(20, 3).unwrap();
    assert_eq!(visible.lines[..2], original.lines[..2]);
    assert_eq!(visible.lines[2].trim_end(), "notice");
    assert_eq!(visible.cursor, original.cursor);
    assert_eq!(visible.status, "notice");
    let one = s.tui.frame(20, 1).unwrap();
    assert_eq!(one.lines[0], "first");
    assert_eq!(one.status, "");
    NOW.set(s.deadline());
    s.tui.tick().unwrap();
    let ctx = s.host.own();
    let rd = cell::resolve(&ctx, ROOT, "/self/notifications/view").unwrap();
    let view: window::View = decode(&ops::bytes(&ctx, rd).unwrap()).unwrap();
    assert_eq!(view.over, NONE);
}

#[test]
fn simultaneous_expiry_and_arrival_shows_the_new_message() {
    let mut s = Scene::new("notification-arrival-at-expiry");
    s.emit(6, "old");
    s.tui.tick().unwrap();
    NOW.set(s.deadline());
    s.emit(6, "replacement");
    s.tui.tick().unwrap();
    assert_eq!(s.tui.frame(80, 24).unwrap().status, "replacement");
    assert_eq!(s.deadline(), clock() + 3_000_000_000);
}

#[test]
fn malformed_plugin_messages_report_failure_and_recover_on_modify() {
    let mut s = Scene::new("notification-invalid-source");
    s.emitter.1.set(true);
    s.emit(6, "retained");
    s.tui.tick().unwrap();
    assert!(s.tui.frame(80, 24).unwrap().status.contains("Invalid"));
    s.emitter.1.set(false);
    s.emit(6, "recovered");
    s.tui.tick().unwrap();
    assert_eq!(s.tui.frame(80, 24).unwrap().status, "recovered");
    let history = s.history();
    assert!(history.contains("emitter [err] emitter: messages: Invalid"));
    assert!(history.contains("emitter [info] retained"));
    assert!(history.contains("emitter [info] recovered"));
}

#[test]
fn the_kernel_log_gap_names_the_missing_sequences() {
    let rig = Rig::with(
        "notification-log-gap",
        reovim_rig::Limits { log_ring: 3, ..reovim_rig::Limits::default() },
    );
    let mut s = Scene::over(rig);
    let ctx = s.host.own();
    let log = cell::resolve(&ctx, ROOT, "/sys/log").unwrap();
    let entries = reovim_sdk::log::parse(&ops::bytes(&ctx, log).unwrap());
    let from = entries.last().unwrap().seq + 1;
    for n in 0..5 {
        ops::put(&ctx, log, format!("<4>warn-{n}").into_bytes()).unwrap();
    }
    s.tui.tick().unwrap();
    let history = s.history();
    assert!(
        history.contains(&format!("messages {from}..{} were lost", from + 1)),
        "{history}"
    );
    assert!(!history.contains("warn-0"));
    assert!(history.contains("warn-2"));
    assert!(history.contains("warn-4"));
}

#[test]
fn message_batches_preserve_boundaries_and_reject_partial_records() {
    let s = Scene::new("notification-stream-contract");
    s.emit(4, "界界界");
    let ctx = s.host.own();
    let rd = cell::resolve(&ctx, ROOT, "/self/emitter/messages").unwrap();
    let h = ctx.open(rd, Rights::READ).unwrap();
    assert_eq!(ops::read(&ctx, h, 1, 1), Err(Error::Invalid));
    let bytes = ops::read(&ctx, h, 1, 65536).unwrap();
    let messages = reovim_client_region::messages::parse(&bytes).unwrap();
    assert_eq!(messages[0].text, "界界界");
    assert_eq!(messages[0].seq, 1);
    assert_eq!(messages[0].level, 4);
    assert_eq!(ops::read(&ctx, h, 2, 65536).unwrap(), [] as [u8; 0]);
    assert!(
        reovim_client_region::messages::parse(&bytes[..bytes.len() - 1])
            .is_err()
    );
    ops::close(&ctx, h).unwrap();
}

#[test]
fn idle_and_unrelated_input_do_not_poll_the_notification_or_sources() {
    let mut s = Scene::new("notification-no-poll");
    s.emit(4, "warning");
    s.tui.tick().unwrap();
    s.tui.frame(80, 24).unwrap();
    s.tui.tick().unwrap();
    s.tui.tick().unwrap();
    let ctx = s.host.own();
    let view = cell::resolve(&ctx, ROOT, "/self/notifications/view").unwrap();
    let source = cell::resolve(&ctx, ROOT, "/self/emitter/messages").unwrap();
    let view_at = ops::info(&ctx, view).unwrap().atime;
    let source_at = ops::info(&ctx, source).unwrap().atime;
    NOW.set(clock() + 20_000_000);
    s.tui.tick().unwrap();
    assert_eq!(ops::info(&ctx, view).unwrap().atime, view_at);
    assert_eq!(ops::info(&ctx, source).unwrap().atime, source_at);
    s.tui.key(reovim_client_api::Key::Char('x')).unwrap();
    assert_eq!(ops::info(&ctx, source).unwrap().atime, source_at);
    let before = s.rig.sent();
    s.tui.tick().unwrap();
    let subscribed = s.rig.sent() - before;
    s.host.unload("notifications").unwrap();
    s.tui.tick().unwrap();
    s.tui.tick().unwrap();
    let before = s.rig.sent();
    s.tui.tick().unwrap();
    assert_eq!(
        s.rig.sent() - before,
        subscribed,
        "notification subscriptions add no steady idle wire traffic"
    );
}

#[test]
fn long_utf8_notices_and_history_obey_the_named_byte_bounds() {
    let mut s = Scene::new("notification-byte-bounds");
    let text = "界".repeat(2000);
    s.emit(6, &text);
    s.tui.tick().unwrap();
    let history = s.history();
    assert!(history.contains("界界界"));
    assert!(history.ends_with(" [truncated]\n"));
    for n in 0..30 {
        s.emit(6, &format!("long-{n} {text}"));
        s.tui.tick().unwrap();
    }
    let history = s.history();
    assert!(history.len() <= 65536, "named history byte bound");
    assert!(!history.contains("long-0 "));
    assert!(history.contains("long-29 "));
    assert_eq!(
        s.emitter.0.push(&s.host.calls(s.id), 8, "bad"),
        Err(Error::Invalid)
    );
    s.tui.tick().unwrap();
    assert_eq!(s.history(), history);
}

#[test]
fn container_only_plugin_homes_still_expose_their_readable_messages() {
    let mut s = Scene::new("notification-container-home");
    let module = Rc::new(Emitter(Stream::default(), Cell::new(false), true));
    let id =
        s.host.load("container", module.clone(), vec![module.clone()]).unwrap();
    module.0.push(&s.host.calls(id), 6, "readable child").unwrap();
    s.tui.tick().unwrap();
    assert_eq!(s.tui.frame(80, 24).unwrap().status, "readable child");
    assert!(s.history().contains("exported [info] readable child"));
}

#[test]
fn the_latest_changed_stream_wins_over_discovery_order() {
    let mut s = Scene::new("notification-source-order");
    let second = Rc::new(Emitter::default());
    let id =
        s.host.load("second", second.clone(), vec![second.clone()]).unwrap();
    s.tui.tick().unwrap();
    second.0.push(&s.host.calls(id), 6, "earlier second").unwrap();
    s.emit(6, "latest first");
    s.tui.tick().unwrap();
    assert_eq!(s.tui.frame(80, 24).unwrap().status, "latest first");
    second.0.push(&s.host.calls(id), 6, "latest second").unwrap();
    s.tui.tick().unwrap();
    assert_eq!(s.tui.frame(80, 24).unwrap().status, "latest second");
}

#[test]
fn moving_the_view_to_another_role_rebinds_its_deadline_policy() {
    let mut s = Scene::new("notification-role-move");
    s.emit(4, "warning");
    s.tui.tick().unwrap();
    let until = s.deadline();
    let own = s.host.own();
    let mut ctx: &dyn Calls = &own;
    let view = cell::resolve(ctx, ROOT, "/self/notifications/view").unwrap();
    let regions = cell::resolve(ctx, ROOT, "/self/dev/regions").unwrap();
    let h = ctx.open(regions, Rights::WRITE).unwrap();
    let attach = |ctx: &mut &dyn Calls, role: &str| {
        reovim_client_api::chrome::regions::Call(ctx, h)
            .attach(reovim_client_api::chrome::regions::Attachment {
                role: role.into(),
                view,
            })
            .unwrap();
    };
    attach(&mut ctx, "statusline");
    s.tui.tick().unwrap();
    NOW.set(until - 10_000_000);
    assert_eq!(s.tui.wait_ms(20).unwrap(), 20);
    attach(&mut ctx, "notification");
    s.tui.tick().unwrap();
    assert_eq!(s.tui.wait_ms(20).unwrap(), 10);
    ops::close(ctx, h).unwrap();
}

#[test]
fn pending_input_stays_visible_beside_a_writing_notice() {
    use reovim_client_api::Key;
    let mut scene = Scene::vim("notification-pending-input");
    scene.emit(6, "writing");
    scene.tui.tick().unwrap();
    assert_eq!(scene.tui.frame(80, 24).unwrap().status, "writing");
    let history = scene.history();
    let deadline = scene.deadline();
    scene.tui.key(Key::Char('2')).unwrap();
    let first = scene.tui.frame(80, 24).unwrap();
    assert!(first.status.starts_with("writing"));
    assert!(first.status.ends_with('2'));
    scene.tui.key(Key::Char('2')).unwrap();
    assert!(scene.tui.frame(80, 24).unwrap().status.ends_with("22"));
    scene.tui.key(Key::Char('j')).unwrap();
    assert_eq!(scene.tui.frame(80, 24).unwrap().status, "writing");
    scene.tui.key(Key::Char('d')).unwrap();
    assert!(scene.tui.frame(80, 24).unwrap().status.ends_with('d'));
    scene.tui.key(Key::Esc).unwrap();
    assert_eq!(scene.tui.frame(80, 24).unwrap().status, "writing");
    assert_eq!(scene.history(), history);
    assert_eq!(scene.deadline(), deadline);
}

#[test]
fn pending_input_follows_the_focused_split_window() {
    let mut scene = Scene::vim("notification-split-pending");
    scene.emit(6, "writing");
    scene.tui.tick().unwrap();
    reovim_rig::typed(&mut scene.tui, "<C-w>v2");
    let split = scene.tui.frame(80, 24).unwrap();
    assert!(split.status.starts_with("writing"));
    assert!(split.status.ends_with('2'));
    reovim_rig::typed(&mut scene.tui, "<Esc><C-w>w3");
    let original = scene.tui.frame(80, 24).unwrap();
    assert!(original.status.starts_with("writing"));
    assert!(original.status.ends_with('3'));
}

#[test]
fn recording_a_displayed_warning_preserves_the_live_notice_and_deadline() {
    let mut s = Scene::new("record-warning");
    s.emit(6, "written");
    s.tui.tick().unwrap();
    let until = s.deadline();
    NOW.set(2_000_000_000);
    let own = s.host.own();
    let mut ctx: &dyn Calls = &own;
    let path = "/self/dev/regions/notification/view";
    let h = ctx
        .open(cell::resolve(ctx, ROOT, path).unwrap(), Rights::WRITE)
        .unwrap();
    notification::Call(&mut ctx, h)
        .remember(notification::Entry {
            source: "drawer".into(),
            level: 4,
            text: "paint: Gone".into(),
        })
        .unwrap();
    ops::close(ctx, h).unwrap();
    assert!(s.history().ends_with("drawer [warn] paint: Gone\n"));
    s.tui.tick().unwrap();
    assert_eq!(s.tui.frame(80, 24).unwrap().status, "written");
    assert_eq!(s.deadline(), until);
}

#[test]
fn the_next_message_replaces_a_refusal_even_without_a_key() {
    let mut s = Scene::new("replace-refusal");
    s.tui.service("pointer input", Err::<(), _>(Error::Denied));
    s.tui.tick().unwrap();
    assert_eq!(s.tui.frame(80, 24).unwrap().status, "pointer input: Denied");
    s.emit(3, "save failed");
    s.tui.tick().unwrap();
    assert_eq!(s.tui.frame(80, 24).unwrap().status, "save failed");
    s.tui.service("pointer input", Err::<(), _>(Error::Denied));
    s.tui.tick().unwrap();
    assert_eq!(s.tui.frame(80, 24).unwrap().status, "save failed");
    assert_eq!(s.history().matches("pointer input: Denied").count(), 1);
}

#[test]
fn dismissal_preserves_history_and_newer_notices() {
    let mut s = Scene::new("dismiss");
    s.emit(3, "refused");
    s.tui.tick().unwrap();
    assert_eq!(s.tui.frame(80, 24).unwrap().status, "refused");
    let history = s.history();
    let calls = s.host.calls(s.id);
    let seq = s.emitter.0.sequence();
    s.emitter.0.dismiss(&calls, seq).unwrap();
    s.tui.tick().unwrap();
    assert!(s.tui.frame(80, 24).unwrap().status.contains("steady"));
    assert_eq!(s.deadline(), 0);
    assert_eq!(s.history(), history);

    s.emit(3, "refused");
    let first = s.emitter.0.sequence();
    s.emit(3, "refused");
    let second = s.emitter.0.sequence();
    s.emitter.0.dismiss(&calls, first).unwrap();
    s.tui.tick().unwrap();
    assert_eq!(s.tui.frame(80, 24).unwrap().status, "refused");

    let ctx = s.host.own();
    let log = cell::resolve(&ctx, ROOT, "/sys/log").unwrap();
    ops::put(&ctx, log, b"<4>another source".to_vec()).unwrap();
    s.tui.tick().unwrap();
    let history = s.history();
    s.emitter.0.dismiss(&calls, second).unwrap();
    s.tui.tick().unwrap();
    assert_eq!(s.tui.frame(80, 24).unwrap().status, "another source");
    assert_eq!(s.history(), history);
}

struct Starts;
impl Module for Starts {
    fn start(&self, ctx: &dyn Calls, _: Rd) -> Result<(), Error> {
        let log = cell::resolve(ctx, ROOT, "/sys/log")?;
        ops::put(ctx, log, b"<4>a module did not load".to_vec()).map(|_| ())
    }
}
impl Driver for Starts {}

#[test]
fn a_new_client_has_no_line_from_before_it_came() {
    let rig = Rig::new("notification-late");
    rig.file("one", b"first\n");
    let earlier = rig.host();
    let ctx = earlier.own();
    let log = cell::resolve(&ctx, ROOT, "/sys/log").unwrap();
    // More lines than the log holds: the first are gone from it. The
    // quiet ones after the errors set those apart from the new Client by
    // much more than the one read that its start is known to.
    let limit = cell::resolve(&ctx, ROOT, "/sys/limit/log_ring").unwrap();
    ops::put(&ctx, limit, b"600".to_vec()).unwrap();
    let write = |times: usize, line: &str| {
        for _ in 0..times {
            ops::put(&ctx, log, line.as_bytes().to_vec()).unwrap();
        }
    };
    write(100, "<6>quiet");
    write(65, "<3>of another editor");
    write(500, "<6>quiet");
    // The server writes what fails at its start under this name.
    let start = Rc::new(Starts);
    let booted = Booted { module: start.clone(), drivers: vec![start] };
    rig.load("start", booted).unwrap();
    let host = rig.host();
    let table: dev::Table = Box::new(move |_| {
        Some(("test".into(), Stub::booted(&Rc::default(), "steady")))
    });
    let dev = dev::boot(&host, table, Clip::none(), "", Some("one"), None, "")
        .unwrap();
    ops::put(&ctx, log, b"<4>while it starts".to_vec()).unwrap();
    let plugin = reovim_plugin_notifications::boot();
    host.load("notifications", plugin.module, plugin.drivers).unwrap();
    let mut tui = Tui::open(host.clone(), dev).unwrap();
    tui.frame(80, 24).unwrap();
    ops::put(&ctx, log, b"<4>after".to_vec()).unwrap();
    tui.tick().unwrap();
    let ctx = host.own();
    let at = cell::resolve(&ctx, ROOT, "/self/notifications/history").unwrap();
    assert_eq!(
        String::from_utf8(ops::bytes(&ctx, at).unwrap()).unwrap(),
        "/sys/log [warn] a module did not load\n\
         /sys/log [warn] while it starts\n/sys/log [warn] after\n"
    );
}

/// Over a slow link the text is not kept waiting for what the log says.
#[test]
fn the_log_is_read_in_the_turn_after_the_first_frame() {
    let mut s = Scene::new("notification-first");
    let host = s.rig.host();
    let table: dev::Table = Box::new(move |_| {
        Some(("test".into(), Stub::booted(&Rc::default(), "steady")))
    });
    let dev =
        dev::boot(&host, table, Clip::none(), "", None, None, "").unwrap();
    let plugin = reovim_plugin_notifications::boot();
    host.load("notifications", plugin.module, plugin.drivers).unwrap();
    let log = cell::resolve(&host.own(), ROOT, "/sys/log").unwrap();
    ops::put(&host.own(), log, b"<4>while it starts".to_vec()).unwrap();
    s.tui = Tui::open(host.clone(), dev).unwrap();
    s.host = host;
    assert!(s.tui.frame(80, 24).unwrap().status.contains("steady"));
    assert_eq!(s.history(), "");
    assert_eq!(s.tui.tick(), Ok(Step::Changed));
    assert_eq!(s.tui.frame(80, 24).unwrap().status, "while it starts");
    assert_eq!(s.history(), "/sys/log [warn] while it starts\n");
}

/// Reading again mends it, and a person can do nothing about it.
#[test]
fn a_caller_that_missed_events_is_logged_but_not_shown() {
    let mut s = Scene::new("notification-overflow");
    let ctx = s.host.own();
    let limit = cell::resolve(&ctx, ROOT, "/sys/limit/watch_ring").unwrap();
    ops::put(&ctx, limit, b"8".to_vec()).unwrap();
    let log = cell::resolve(&ctx, ROOT, "/sys/log").unwrap();
    for _ in 0..20 {
        ops::put(&ctx, log, b"<6>quiet".to_vec()).unwrap();
    }
    let missed = s.rig.client().since().unwrap();
    assert!(missed.iter().any(|event| event.kind == Kind::Overflow));
    let said = ops::bytes(&ctx, log).unwrap();
    assert!(String::from_utf8_lossy(&said).contains("overflow caller="));
    s.tui.tick().unwrap();
    assert!(s.tui.frame(80, 24).unwrap().status.contains("steady"));
    assert_eq!(s.history(), "");
    ops::put(&ctx, log, b"<4>missing parser".to_vec()).unwrap();
    s.tui.tick().unwrap();
    assert_eq!(s.tui.frame(80, 24).unwrap().status, "missing parser");
}
