//! Generic owners and sources through the declared picker/region doors.

use reovim_client::{
    Host,
    dev::{self, Clip},
};
use reovim_client_api::chrome::picker::Call as PickCall;
use reovim_client_api::chrome::{pick_owner, picker, regions};
use reovim_client_api::{Key, NONE, keyboard, origin, resolver, window};
use reovim_kernel_interface::{
    Calls, Driver, DriverId, Error, Flags, Hash, Module, Rd, Reply, Rights,
};
use reovim_rig::Rig;
use reovim_sdk::{cell, decode, ops, walk::ROOT};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

reovim_sdk::declare! {
    api tree ver 1 {
        0 add(name: utf8(1024)) -> Rd: WRITE;
        1 rename(args: Rename) -> (): WRITE;
        2 remove(rd: Rd) -> (): WRITE;
    }
    record Rename { rd: Rd, name: utf8(1024) }
}

#[derive(Default)]
struct Owner {
    trace: RefCell<Vec<Option<u64>>>,
    fail: Cell<bool>,
    queries: RefCell<Vec<pick_owner::Query>>,
    previews: RefCell<Vec<pick_owner::Choice>>,
}

impl Module for Owner {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let rd = ctx.register(DriverId(0), home, Some("pick"))?;
        ctx.report(rd, Flags::READ.union(Flags::WRITE), &[pick_owner::decl()])?;
        let source = ctx.register(DriverId(0), home, Some("source"))?;
        ctx.report(
            source,
            Flags::READ.union(Flags::WRITE).union(Flags::CONTAINER),
            &[tree::decl()],
        )
    }
}

impl Driver for Owner {
    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }
    fn call(
        &self,
        ctx: &dyn Calls,
        rd: u64,
        api: Hash,
        method: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        if api == tree::hash() {
            return tree::dispatch(self, ctx, Rd(rd), method, input).into();
        }
        pick_owner::dispatch(self, ctx, Rd(rd), method, input).into()
    }
}

impl tree::Api for Owner {
    fn add(
        &self,
        ctx: &dyn Calls,
        source: Rd,
        name: String,
    ) -> Result<Rd, Error> {
        let rd = ctx.register(DriverId(0), source, Some(&name))?;
        ctx.report(rd, Flags::READ, &[])?;
        Ok(rd)
    }
    fn rename(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        args: tree::Rename,
    ) -> Result<(), Error> {
        ctx.name(args.rd, Some(&args.name))
    }
    fn remove(&self, ctx: &dyn Calls, _: Rd, rd: Rd) -> Result<(), Error> {
        ctx.unregister(rd)
    }
}

impl pick_owner::Api for Owner {
    fn choose(
        &self,
        _: &dyn Calls,
        _: Rd,
        choice: pick_owner::Choice,
    ) -> Result<(), Error> {
        self.trace.borrow_mut().push(Some(choice.id));
        if self.fail.get() { Err(Error::Denied) } else { Ok(()) }
    }
    fn cancel(&self, _: &dyn Calls, _: Rd, _: u64) -> Result<(), Error> {
        self.trace.borrow_mut().push(None);
        Ok(())
    }
    fn query(
        &self,
        _: &dyn Calls,
        _: Rd,
        query: pick_owner::Query,
    ) -> Result<(), Error> {
        self.queries.borrow_mut().push(query);
        Ok(())
    }
    fn preview(
        &self,
        _: &dyn Calls,
        _: Rd,
        choice: pick_owner::Choice,
    ) -> Result<(), Error> {
        self.previews.borrow_mut().push(choice);
        Ok(())
    }
}

struct Scene {
    _rig: Rig,
    host: Rc<Host>,
    owner: Rc<Owner>,
    epoch: Cell<u64>,
}

impl Scene {
    fn new(name: &str) -> Self {
        let rig = Rig::new(name);
        let host = rig.utilities();
        dev::boot(&host, Box::new(|_| None), Clip::none(), "", None, None, "")
            .unwrap();
        let owner = Rc::new(Owner::default());
        host.load("owner", owner.clone(), vec![owner.clone()]).unwrap();
        let plugin = reovim_plugin_picker::boot();
        host.load("picker", plugin.module, plugin.drivers).unwrap();
        Self { _rig: rig, host, owner, epoch: Cell::new(0) }
    }
    fn at(&self, path: &str) -> Rd {
        cell::resolve(&self.host.own(), ROOT, path).unwrap()
    }
    fn items(&self, items: Vec<picker::Item>) -> Result<(), Error> {
        let own = self.host.own();
        let mut ctx: &dyn Calls = &own;
        let h = ctx.open(self.at("/self/picker/open"), Rights::WRITE)?;
        let result = picker::Call(&mut ctx, h).items(picker::Items {
            owner: self.at("/self/owner/pick"),
            prompt: "Find> ".into(),
            items,
        });
        ops::shut(ctx, &[h]);
        result.map(|epoch| self.epoch.set(epoch))
    }
    fn start(&self) -> Result<(), Error> {
        let own = self.host.own();
        let mut ctx: &dyn Calls = &own;
        let h = ctx.open(self.at("/self/picker/open"), Rights::WRITE)?;
        let result = picker::Call(&mut ctx, h).start(picker::Start {
            owner: self.at("/self/owner/pick"),
            prompt: "Find> ".into(),
            live: false,
        });
        ops::shut(ctx, &[h]);
        result.map(|epoch| self.epoch.set(epoch))
    }

    fn append(
        &self,
        items: Vec<picker::Item>,
        done: bool,
    ) -> Result<(), Error> {
        let own = self.host.own();
        let mut ctx: &dyn Calls = &own;
        let h = ctx.open(self.at("/self/picker/open"), Rights::WRITE)?;
        let result = picker::Call(&mut ctx, h).append(picker::Batch {
            owner: self.at("/self/owner/pick"),
            epoch: self.epoch.get(),
            items,
            done,
            status: String::new(),
        });
        ops::shut(ctx, &[h]);
        result
    }

    fn children(&self) -> Result<(), Error> {
        let own = self.host.own();
        let mut ctx: &dyn Calls = &own;
        let h = ctx.open(self.at("/self/picker/open"), Rights::WRITE)?;
        let result = picker::Call(&mut ctx, h).children(picker::Open {
            owner: self.at("/self/owner/pick"),
            prompt: "Find> ".into(),
            source: self.at("/self/owner/source"),
        });
        ops::shut(ctx, &[h]);
        result.map(|epoch| self.epoch.set(epoch))
    }
    fn key(&self, key: Key) -> Result<bool, Error> {
        let own = self.host.own();
        let mut ctx: &dyn Calls = &own;
        let rd = self.at("/self/dev/regions");
        let h = ctx.open(rd, Rights::WRITE)?;
        let input = resolver::Input {
            press: keyboard::Press { key: key.code(), when: 27, source: rd },
            origin: origin::TYPED,
            released: false,
        };
        let result = regions::Call(&mut ctx, h).route(input);
        ops::shut(ctx, &[h]);
        result
    }
    fn shown(&self) -> String {
        let ctx = self.host.own();
        let view: window::View =
            decode(&ops::bytes(&ctx, self.at("/self/picker/view")).unwrap())
                .unwrap();
        if view.over == NONE {
            String::new()
        } else {
            String::from_utf8(ops::bytes(&ctx, view.over).unwrap()).unwrap()
        }
    }
    fn add(&self, name: &str) -> Rd {
        let own = self.host.own();
        let mut ctx: &dyn Calls = &own;
        let h = ctx.open(self.at("/self/owner/source"), Rights::WRITE).unwrap();
        let rd = tree::Call(&mut ctx, h).add(name.into()).unwrap();
        ops::shut(ctx, &[h]);
        rd
    }
}

fn item(id: u64, text: &str) -> picker::Item {
    picker::Item { id, text: text.into(), doc: String::new() }
}

#[test]
fn query_ranking_navigation_and_choice_keep_opaque_ids() {
    let s = Scene::new("picker-query");
    assert_eq!(s.key(Key::Char('x')), Ok(false));
    s.items(vec![item(40, "alpha"), item(70, "beta"), item(90, "Beta")])
        .unwrap();
    assert_eq!(s.items(vec![]), Err(Error::Busy));
    assert!(s.shown().contains("> alpha"));
    s.key(Key::Char('b')).unwrap();
    assert!(s.shown().starts_with("Find> b\n> beta"));
    assert!(!s.shown().contains("alpha"));
    s.key(Key::Ctrl('n')).unwrap();
    assert!(s.shown().contains("> Beta"));
    s.key(Key::Enter).unwrap();
    assert_eq!(*s.owner.trace.borrow(), [Some(90)]);
    assert_eq!(s.shown(), "");
    assert_eq!(s.key(Key::Char('x')), Ok(false));
}

#[test]
fn invalid_and_oversized_sources_preserve_focus_before_opening() {
    let s = Scene::new("picker-limits");
    assert_eq!(s.items(vec![item(1, "a"), item(1, "b")]), Err(Error::Invalid));
    assert_eq!(s.key(Key::Char('x')), Ok(false));
    let items = (0..5000)
        .map(|id| picker::Item {
            id,
            text: String::new(),
            doc: "x".repeat(4096),
        })
        .collect();
    assert_eq!(s.items(items), Err(Error::NoSpace));
    assert_eq!(s.shown(), "");
    assert_eq!(s.key(Key::Char('x')), Ok(false));
    s.items(vec![item(2, "valid")]).unwrap();
    assert!(s.shown().contains("valid"));
}

#[test]
fn query_limit_refuses_atomically_and_escape_cancels_once() {
    let s = Scene::new("picker-query-limit");
    s.items(vec![item(1, "x")]).unwrap();
    for _ in 0..256 {
        s.key(Key::Char('x')).unwrap();
    }
    let before = s.shown();
    assert_eq!(s.key(Key::Char('x')), Err(Error::NoSpace));
    assert_eq!(s.shown(), before);
    s.key(Key::Esc).unwrap();
    assert_eq!(*s.owner.trace.borrow(), [None]);
    assert_eq!(s.key(Key::Esc), Ok(false));
}

#[test]
fn owner_removal_returns_focus_before_delivering_the_next_key() {
    let s = Scene::new("picker-owner-gone");
    s.items(vec![item(1, "x")]).unwrap();
    s.host.unload("owner").unwrap();
    assert_eq!(s.key(Key::Char('x')), Ok(false));
    assert_eq!(s.shown(), "");
    assert_eq!(*s.owner.trace.borrow(), []);
}

#[test]
fn child_addition_and_rename_refresh_snapshot_without_reopening() {
    let s = Scene::new("picker-children");
    let alpha = s.add("alpha");
    s.children().unwrap();
    assert!(s.shown().contains("alpha"));
    let beta = s.add("beta");
    assert!(s.shown().contains("beta"));
    let own = s.host.own();
    let mut ctx: &dyn Calls = &own;
    let h = ctx.open(s.at("/self/owner/source"), Rights::WRITE).unwrap();
    tree::Call(&mut ctx, h)
        .rename(tree::Rename { rd: alpha, name: "zeta".into() })
        .unwrap();
    assert!(s.shown().contains("zeta"));
    assert!(!s.shown().contains("alpha"));
    tree::Call(&mut ctx, h).remove(alpha).unwrap();
    assert!(!s.shown().contains("zeta"));
    s.key(Key::Enter).unwrap();
    assert_eq!(*s.owner.trace.borrow(), [Some(beta.0)]);
    ops::shut(ctx, &[h]);
}

#[test]
fn source_removal_cancels_and_returns_focus() {
    let s = Scene::new("picker-source-gone");
    s.add("alpha");
    s.children().unwrap();
    let own = s.host.own();
    let mut ctx: &dyn Calls = &own;
    let source = s.at("/self/owner/source");
    let h = ctx.open(source, Rights::WRITE).unwrap();
    tree::Call(&mut ctx, h).remove(source).unwrap();
    assert_eq!(s.key(Key::Char('x')), Ok(false));
    assert_eq!(s.shown(), "");
    assert_eq!(*s.owner.trace.borrow(), [None]);
    ops::shut(ctx, &[h]);
}

fn layout_scene(
    name: &str,
) -> (Scene, Rc<reovim_plugin_vim_host::Editor>, reovim_client_tui::Tui) {
    let rig = Rig::new(name);
    rig.file("one", b"first line\nsecond line\n");
    let host = rig.searching(None);
    let editor = reovim_plugin_vim_host::Editor::new();
    let vim = editor.clone();
    let dev = dev::boot(
        &host,
        Box::new(move |_| Some(("vim".into(), vim.booted()))),
        Clip::none(),
        "",
        Some("one"),
        None,
        "",
    )
    .unwrap();
    let owner = Rc::new(Owner::default());
    host.load("owner", owner.clone(), vec![owner.clone()]).unwrap();
    for (name, plugin) in [
        ("picker", reovim_plugin_picker::boot()),
        ("minibuffer", reovim_plugin_minibuffer::boot()),
        ("bufferline", reovim_plugin_bufferline::boot()),
        ("statusline", reovim_plugin_statusline::boot()),
    ] {
        host.load(name, plugin.module, plugin.drivers).unwrap();
    }
    let mut tui = reovim_client_tui::Tui::open(host.clone(), dev).unwrap();
    reovim_rig::frame(&mut tui);
    (Scene { _rig: rig, host, owner, epoch: Cell::new(0) }, editor, tui)
}

#[test]
fn drawer_clips_eight_rows_and_keeps_the_selected_row_visible() {
    let (s, editor, mut tui) = layout_scene("picker-layout");
    let before = editor.position();
    s.items((0..20).map(|id| item(id, &format!("item{id}"))).collect())
        .unwrap();
    tui.tick().unwrap();
    let shown = tui.frame(80, 24).unwrap();
    assert_eq!(shown.lines[15].trim_end(), "Find>");
    assert_eq!(shown.lines[16].trim_end(), "> item0");
    assert_eq!(shown.lines[23].trim_end(), "  item7");
    assert_eq!(shown.cursor, (15, 6));
    reovim_rig::typed(
        &mut tui,
        "<C-n><C-n><C-n><C-n><C-n><C-n><C-n><C-n><C-n>",
    );
    let shown = tui.frame(80, 24).unwrap();
    assert_eq!(shown.lines[23].trim_end(), "> item9");
    assert!(shown.runs[23].iter().any(|run| run.style
        == reovim_sdk::sgr::look(reovim_sdk::sgr::PICKER_SELECTION)));
    assert_eq!(editor.position(), before);
    assert_eq!(editor.text(), "first line\nsecond line\n");
    reovim_rig::typed(&mut tui, "<Esc>");
    assert_eq!(editor.position(), before);
}

#[test]
fn tiny_heights_keep_the_query_and_an_editing_row_when_possible() {
    let (s, editor, mut tui) = layout_scene("picker-tiny");
    reovim_rig::typed(&mut tui, ":set noscrollbar<CR>");
    s.items(vec![item(1, "alpha"), item(2, "beta")]).unwrap();
    tui.tick().unwrap();
    for rows in 1..=4 {
        let shown = tui.frame(24, rows).unwrap();
        assert!(shown.lines.iter().any(|line| line.starts_with("Find> ")));
        assert!(shown.cursor.0 < rows);
        if rows >= 2 {
            assert_eq!(shown.lines[0], "first line");
        }
    }
    assert_eq!(editor.text(), "first line\nsecond line\n");
}

#[test]
fn callback_failure_still_releases_focus_and_does_not_repeat_choice() {
    let s = Scene::new("picker-callback-failed");
    s.items(vec![item(12, "alpha")]).unwrap();
    s.owner.fail.set(true);
    assert_eq!(s.key(Key::Enter), Ok(true));
    assert_eq!(*s.owner.trace.borrow(), [Some(12)]);
    assert_eq!(s.key(Key::Enter), Ok(false));
}

#[test]
fn streaming_keeps_the_query_and_selected_identity_through_new_arrivals() {
    let s = Scene::new("picker-stream");
    s.start().unwrap();
    assert!(s.shown().contains("[loading 0]"));
    s.key(Key::Char('a')).unwrap();
    s.append(vec![item(1, "alpha"), item(2, "beta")], false).unwrap();
    assert!(s.shown().contains("Find> a  [loading 2]"));
    s.key(Key::Down).unwrap();
    s.append(vec![item(3, "a")], true).unwrap();
    let shown = s.shown();
    assert!(shown.starts_with("Find> a\n"));
    assert!(shown.contains("> beta"));
    assert!(!shown.contains("loading"));
    s.key(Key::Enter).unwrap();
    assert_eq!(*s.owner.trace.borrow(), [Some(2)]);
}

#[test]
fn invalid_late_batch_discards_the_stream_and_restores_focus() {
    let s = Scene::new("picker-stream-invalid");
    s.start().unwrap();
    s.append(vec![item(1, "alpha")], false).unwrap();
    assert_eq!(
        s.append(vec![item(1, "duplicate")], false),
        Err(Error::Invalid)
    );
    assert_eq!(s.shown(), "");
    assert_eq!(s.key(Key::Char('x')), Ok(false));
    assert_eq!(*s.owner.trace.borrow(), [None]);
}

#[test]
fn cumulative_stream_bound_refuses_and_cancels_instead_of_trimming() {
    let s = Scene::new("picker-stream-full");
    s.start().unwrap();
    let batch = |start| {
        (start..start + 2048)
            .map(|id| picker::Item {
                id,
                text: "x".repeat(1024),
                doc: "d".repeat(4096),
            })
            .collect()
    };
    s.append(batch(0), false).unwrap();
    assert_eq!(s.append(batch(2048), true), Err(Error::NoSpace));
    assert_eq!(s.shown(), "");
    assert_eq!(s.key(Key::Enter), Ok(false));
    assert_eq!(*s.owner.trace.borrow(), [None]);
}

#[test]
fn narrow_query_keeps_a_wide_unicode_cursor_and_escaped_labels() {
    let (s, _, mut tui) = layout_scene("picker-query-unicode");
    s.items(vec![item(1, "界界\u{1b}[2J")]).unwrap();
    tui.tick().unwrap();
    s.key(Key::Char('界')).unwrap();
    s.key(Key::Char('界')).unwrap();
    tui.tick().unwrap();
    let shown = tui.frame(6, 4).unwrap();
    assert!(shown.cursor.0 < 4 && shown.cursor.1 < 6);
    assert!(shown.lines.iter().any(|line| line.contains("界界")), "{shown:?}");
    assert!(!s.shown().contains('\u{1b}'));
    assert!(s.shown().contains("界界^[[2J"), "{}", s.shown());
}

#[test]
fn attachment_is_a_float_and_query_choice_preserve_the_editing_window() {
    use reovim_client_api::windows::{tabs, windows};
    let (s, editor, mut tui) = layout_scene("picker-float-bridge");
    let ctx = s.host.own();
    let manager = s.at("/self/dev/windows");
    let h = ctx.open(manager, Rights::READ).unwrap();
    let mut calls: &dyn Calls = &ctx;
    let before = windows::Call(&mut calls, h).current().unwrap();
    let window = s.at("/self/dev/regions/picker/window");
    let float: Rd = decode(&ops::bytes(&ctx, window).unwrap()).unwrap();
    let facts = windows::Call(&mut calls, h).inspect(float).unwrap();
    assert!(facts.floating);
    s.items(vec![item(40, "alpha"), item(70, "beta")]).unwrap();
    tui.tick().unwrap();
    reovim_rig::typed(&mut tui, "bet");
    let frame = tui.frame(80, 24).unwrap();
    assert!(frame.lines.iter().any(|line| line.starts_with("Find> bet")));
    assert_eq!(
        windows::Call(&mut calls, h).current().unwrap().window,
        before.window
    );
    reovim_rig::typed(&mut tui, "<CR>");
    assert_eq!(*s.owner.trace.borrow(), [Some(70)]);
    assert_eq!(editor.text(), "first line\nsecond line\n");
    let tabs_rd = s.at("/self/dev/tabs");
    let th = ctx.open(tabs_rd, Rights::WRITE).unwrap();
    let tab = tabs::Call(&mut calls, th)
        .create(reovim_client_api::open::Ask {
            target: s.at("/module/fs/root/one"),
            plugin: String::new(),
            name: String::new(),
            line: 0,
            locator: String::new(),
        })
        .unwrap();
    s.items(vec![item(70, "beta")]).unwrap();
    tui.tick().unwrap();
    tui.frame(80, 24).unwrap();
    let current_float: Rd = decode(&ops::bytes(&ctx, window).unwrap()).unwrap();
    assert_eq!(current_float, float);
    assert_eq!(windows::Call(&mut calls, h).inspect(float).unwrap().tab, tab);
    reovim_rig::typed(&mut tui, "<Esc>");
    ops::close(&ctx, th).unwrap();
    ops::close(&ctx, h).unwrap();
}

fn bridge_refusal(tile: bool) {
    use reovim_client_api::windows::windows;
    let s = Scene::new(if tile {
        "picker-tile-refusal"
    } else {
        "picker-focus-refusal"
    });
    let ctx = s.host.own();
    let h = ctx
        .open(s.at("/self/dev/windows"), Rights::READ.union(Rights::WRITE))
        .unwrap();
    let mut calls: &dyn Calls = &ctx;
    let mut call = windows::Call(&mut calls, h);
    let float: Rd = decode(
        &ops::bytes(&ctx, s.at("/self/dev/regions/picker/window")).unwrap(),
    )
    .unwrap();
    let before = call.current().unwrap();
    let placement = call.placement(float).unwrap();
    let result = if tile {
        call.tile(float)
    } else {
        let mut request = placement.request.clone();
        request.focusable = true;
        call.floating(request)
    };
    assert_eq!(result, Err(Error::Invalid));
    assert_eq!(call.current().unwrap(), before);
    assert_eq!(call.placement(float).unwrap(), placement);
    ops::close(&ctx, h).unwrap();
}

#[test]
fn attachment_float_refuses_tiling_without_changing_state() {
    bridge_refusal(true);
}

#[test]
fn attachment_float_refuses_editing_focus_without_changing_state() {
    bridge_refusal(false);
}

impl Scene {
    fn live(&self) -> u64 {
        self.picker(|call| {
            call.start(picker::Start {
                owner: self.at("/self/owner/pick"),
                prompt: "Grep> ".into(),
                live: true,
            })
        })
        .unwrap()
    }

    fn picker<T>(
        &self,
        action: impl FnOnce(&mut PickCall<'_, &dyn Calls>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let own = self.host.own();
        let mut ctx: &dyn Calls = &own;
        let h = ctx.open(self.at("/self/picker/open"), Rights::WRITE)?;
        let result = action(&mut picker::Call(&mut ctx, h));
        ops::shut(ctx, &[h]);
        result
    }

    fn replace(
        &self,
        epoch: u64,
        items: Vec<picker::Item>,
        valid: bool,
    ) -> Result<(), Error> {
        let status = if valid { "Found" } else { "Invalid pattern" };
        self.picker(|call| {
            call.replace(picker::Replacement {
                owner: self.at("/self/owner/pick"),
                epoch,
                items,
                valid,
                done: false,
                status: status.into(),
            })
        })
    }

    fn batch(&self, epoch: u64, items: Vec<picker::Item>) -> Result<(), Error> {
        self.picker(|call| {
            call.append(picker::Batch {
                owner: self.at("/self/owner/pick"),
                epoch,
                items,
                done: false,
                status: "Searching".into(),
            })
        })
    }

    fn preview(&self, epoch: u64, id: u64, text: &str) -> Result<(), Error> {
        self.picker(|call| {
            call.preview(picker::Preview {
                owner: self.at("/self/owner/pick"),
                epoch,
                id,
                text: text.into(),
            })
        })
    }

    fn latest(&self) -> pick_owner::Query {
        self.owner.queries.borrow().last().unwrap().clone()
    }
}

#[test]
fn live_epochs_drop_old_batches_cancel_and_preview_after_query_edits() {
    let s = Scene::new("picker-live-epoch");
    let first = s.live();
    assert_eq!(
        s.latest(),
        pick_owner::Query { epoch: first, text: String::new() }
    );
    s.replace(first, vec![], true).unwrap();
    s.batch(first, vec![item(1, "z-first"), item(2, "a-second")]).unwrap();
    assert!(s.shown().contains("> z-first\n  a-second"), "producer order");
    assert_eq!(
        s.owner.previews.borrow().last(),
        Some(&pick_owner::Choice { epoch: first, id: 1 })
    );
    s.key(Key::Char('q')).unwrap();
    let query = s.latest();
    assert_eq!(query.text, "q");
    assert!(query.epoch > first);
    assert!(s.shown().contains("z-first"), "last valid rows stay visible");
    s.key(Key::Enter).unwrap();
    assert_eq!(*s.owner.trace.borrow(), [], "stale selection is disabled");
    s.batch(first, vec![item(3, "stale-row")]).unwrap();
    s.picker(|call| {
        call.cancel(picker::Cancel {
            owner: s.at("/self/owner/pick"),
            epoch: first,
        })
    })
    .unwrap();
    assert!(!s.shown().contains("stale-row"));
    s.replace(query.epoch, vec![], false).unwrap();
    assert!(s.shown().contains("Invalid pattern"));
    assert!(s.shown().contains("z-first"));
    s.key(Key::Enter).unwrap();
    assert_eq!(*s.owner.trace.borrow(), []);
    s.key(Key::Char('x')).unwrap();
    let latest = s.latest();
    s.replace(latest.epoch, vec![item(9, "new-result")], true).unwrap();
    s.preview(first, 9, "stale-preview").unwrap();
    s.preview(latest.epoch, 9, "line one\nline two\nline three\nline four")
        .unwrap();
    let shown = s.shown();
    assert!(!shown.contains("stale-preview"));
    assert!(shown.contains("new-result"));
    s.key(Key::Enter).unwrap();
    assert_eq!(*s.owner.trace.borrow(), [Some(9)]);
    assert_eq!(s.shown(), "");
}

#[test]
fn live_empty_query_clears_rows_and_reopen_never_reuses_an_epoch() {
    let s = Scene::new("picker-live-empty");
    let first = s.live();
    s.key(Key::Char('x')).unwrap();
    let epoch = s.latest().epoch;
    s.replace(epoch, vec![item(1, "previous")], true).unwrap();
    s.key(Key::Backspace).unwrap();
    assert_eq!(s.latest().text, "");
    assert!(!s.shown().contains("previous"));
    s.key(Key::Esc).unwrap();
    let reopened = s.live();
    assert!(reopened > epoch && epoch > first);
    s.batch(epoch, vec![item(2, "stale-after-reopen")]).unwrap();
    assert!(!s.shown().contains("stale-after-reopen"));
    s.key(Key::Esc).unwrap();
    assert_eq!(*s.owner.trace.borrow(), [None, None]);
}

#[test]
fn live_preview_tracks_selected_identity_and_clips_its_rows() {
    let (s, editor, mut tui) = layout_scene("picker-live-preview");
    let before = editor.position();
    let epoch = s.live();
    s.replace(epoch, vec![item(10, "first"), item(20, "second")], true)
        .unwrap();
    s.key(Key::Down).unwrap();
    assert_eq!(
        s.owner.previews.borrow().last(),
        Some(&pick_owner::Choice { epoch, id: 20 })
    );
    s.preview(epoch, 10, "old identity").unwrap();
    s.preview(epoch, 20, "one\ntwo\nthree\nfour").unwrap();
    tui.tick().unwrap();
    let view = tui.frame(80, 24).unwrap();
    assert!(view.lines.iter().any(|line| line.contains("three")));
    assert!(!view.lines.iter().any(|line| line.contains("four")));
    assert!(!view.lines.iter().any(|line| line.contains("old identity")));
    s.key(Key::Esc).unwrap();
    assert_eq!(editor.position(), before);
    assert_eq!(s.key(Key::Char('x')), Ok(false));
}

#[test]
fn live_append_cannot_publish_before_the_query_has_a_valid_replacement() {
    let s = Scene::new("picker-live-unaccepted");
    s.live();
    s.key(Key::Char('q')).unwrap();
    assert_eq!(
        s.batch(s.latest().epoch, vec![item(1, "unaccepted")]),
        Err(Error::Invalid)
    );
    assert_eq!(s.shown(), "");
    assert_eq!(s.key(Key::Char('x')), Ok(false));
    assert_eq!(*s.owner.trace.borrow(), [None]);
}
