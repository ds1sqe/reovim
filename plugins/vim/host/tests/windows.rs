//! Window context ownership through the public Client manager.
mod common;
#[path = "windows/conditions.rs"]
mod conditions;
#[path = "windows/directory.rs"]
mod directory;
#[path = "windows/floats.rs"]
mod floats;
#[path = "windows/mode.rs"]
mod mode;
#[path = "windows/options.rs"]
mod option_list;
#[path = "windows/output.rs"]
mod output;
#[path = "windows/places.rs"]
mod places;
#[path = "windows/publication.rs"]
mod publication;
#[path = "windows/scroll.rs"]
mod scroll;
#[path = "windows/scroll_reference.rs"]
mod scroll_reference;
#[path = "windows/scroll_rows.rs"]
mod scroll_rows;
#[path = "windows/share.rs"]
mod share;
#[path = "windows/tabs_reference.rs"]
mod tabs_reference;

use std::cell::{Cell, RefCell};
use std::fmt::Write as _;
use std::rc::Rc;

use reovim_client::{Host, dev};
use reovim_client_api::windows::{geometry, tabs, window_owner, windows};
use reovim_client_api::{NONE, open, window};
use reovim_kernel_interface::{
    Calls, Driver, DriverId, Error, Flags, Hash, Module, ModuleId, Rd, Reply,
    Rights,
};
use reovim_plugin_vim::notation::keys;
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, SaveSource};
use reovim_sdk::{cell, decode, ops, walk::ROOT};

struct Fitting {
    rd: Cell<Rd>,
    pages: RefCell<Vec<geometry::Weights>>,
    fail: Cell<bool>,
}

impl Fitting {
    fn weights(&self, after: Rd) -> Result<geometry::Weights, Error> {
        if after != NONE && self.fail.get() {
            return Err(Error::Busy);
        }
        let pages = self.pages.borrow();
        if pages.is_empty() {
            return Ok(geometry::Weights { items: vec![], next: NONE });
        }
        let at = if after == NONE {
            0
        } else {
            pages
                .iter()
                .position(|page| page.next == after)
                .ok_or(Error::Invalid)?
                + 1
        };
        pages.get(at).cloned().ok_or(Error::Invalid)
    }
}

impl Module for Fitting {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let rd = ctx.register(DriverId(0), home, Some("geometry"))?;
        ctx.report(rd, Flags::READ, &[geometry::decl()])?;
        self.rd.set(rd);
        Ok(())
    }
}

impl Driver for Fitting {
    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }
    fn call(
        &self,
        ctx: &dyn Calls,
        h: u64,
        _: Hash,
        method: u16,
        bytes: &[u8],
    ) -> Reply<Vec<u8>> {
        geometry::dispatch(self, ctx, Rd(h), method, bytes).into()
    }
}

impl geometry::Api for Fitting {
    fn modal(
        &self,
        _: &dyn Calls,
        _: Rd,
        _: geometry::Tree,
    ) -> Result<Rd, Error> {
        Ok(NONE)
    }

    fn equalize(
        &self,
        _: &dyn Calls,
        _: Rd,
        request: geometry::Equalize,
    ) -> Result<geometry::Weights, Error> {
        self.weights(request.after)
    }

    fn bounds(&self, _: &dyn Calls, _: Rd) -> Result<window::Size, Error> {
        Ok(window::Size { cols: 80, rows: 23 })
    }
    fn split(
        &self,
        _: &dyn Calls,
        _: Rd,
        request: geometry::Split,
    ) -> Result<geometry::Weights, Error> {
        self.weights(request.after)
    }
    fn allocate(
        &self,
        _: &dyn Calls,
        _: Rd,
        _: geometry::Page,
    ) -> Result<geometry::Rects, Error> {
        Err(Error::Unsupported)
    }
    fn neighbour(
        &self,
        _: &dyn Calls,
        _: Rd,
        _: geometry::Neighbour,
    ) -> Result<Rd, Error> {
        Err(Error::Unsupported)
    }
    fn hit(&self, _: &dyn Calls, _: Rd, _: geometry::Hit) -> Result<Rd, Error> {
        Err(Error::Unsupported)
    }
    fn resize(
        &self,
        _: &dyn Calls,
        _: Rd,
        request: geometry::Resize,
    ) -> Result<geometry::Weights, Error> {
        self.weights(request.after)
    }
    fn fit(
        &self,
        _: &dyn Calls,
        _: Rd,
        request: geometry::Fit,
    ) -> Result<geometry::Weights, Error> {
        self.weights(request.after)
    }
}

struct Windows {
    rig: Rig,
    host: Rc<Host>,
    editor: Rc<Editor>,
    manager: Rd,
    first: Rd,
    fitting: Rc<Fitting>,
}

impl Windows {
    fn new(name: &str) -> Self {
        Self::built(name, true)
    }

    fn built(name: &str, mock: bool) -> Self {
        Self::starting_at(name, mock, Editor::new(), Some("a"))
    }

    fn starting_at(
        name: &str,
        mock: bool,
        editor: Rc<Editor>,
        file: Option<&str>,
    ) -> Self {
        let rig = Rig::new(name);
        rig.file("a", b"alpha\nbeta\ngamma\ndelta\n");
        rig.file("b", b"other\n");
        std::fs::create_dir(rig.dir().join("dir")).unwrap();
        let host = rig.utilities();
        let provider = reovim_plugin_explorer::provider();
        host.load("directories", provider.module, provider.drivers).unwrap();
        let service =
            cell::resolve(&host.own(), ROOT, "/self/directories/list").unwrap();
        editor.directory_provider(service, None);
        let retained_editor = editor.clone();
        let table: dev::Table = Box::new(move |want| match want {
            dev::Want::Named("cli") => {
                Some(("cli".into(), reovim_plugin_cli::boot()))
            }
            dev::Want::Named("other") => {
                Some(("other".into(), Editor::new().booted()))
            }
            dev::Want::Cell | dev::Want::Named("vim") => {
                Some(("vim".into(), editor.booted()))
            }
            dev::Want::Container | dev::Want::Named("explorer") => {
                Some(("explorer".into(), reovim_plugin_explorer::boot()))
            }
            dev::Want::Named(_) => None,
        });
        let root =
            dev::boot(&host, table, dev::Clip::none(), "", file, None, "")
                .unwrap();
        let mini = reovim_plugin_minibuffer::boot();
        host.load("minibuffer", mini.module, mini.drivers).unwrap();
        let fitting = Rc::new(Fitting {
            rd: Cell::new(NONE),
            pages: RefCell::new(vec![]),
            fail: Cell::new(false),
        });
        host.load("fitting", fitting.clone(), vec![fitting.clone()]).unwrap();
        let ctx = host.own();
        let manager = cell::resolve(&ctx, root, "windows").unwrap();
        let first = cell::resolve(&ctx, manager, "0").unwrap();
        let it = Self {
            rig,
            host: host.clone(),
            editor: retained_editor,
            manager,
            first,
            fitting: fitting.clone(),
        };
        if mock {
            it.api(|call| call.geometry(fitting.rd.get())).unwrap();
        }
        it.view(first);
        it
    }

    fn with_tui(name: &str) -> (Self, reovim_client_tui::Tui) {
        let it = Self::built(name, false);
        let root = ops::parent(&it.host.own(), it.manager).unwrap();
        let mut tui =
            reovim_client_tui::Tui::open(it.host.clone(), root).unwrap();
        tui.frame(80, 23).unwrap();
        (it, tui)
    }

    fn api<T, F>(&self, run: F) -> Result<T, Error>
    where
        F: FnOnce(&mut windows::Call<'_, &dyn Calls>) -> Result<T, Error>,
    {
        let ctx = self.host.own();
        let h = ctx.open(self.manager, Rights::READ.union(Rights::WRITE))?;
        let mut calls: &dyn Calls = &ctx;
        let result = run(&mut windows::Call(&mut calls, h));
        ops::close(&ctx, h)?;
        result
    }

    fn tabs<T, F>(&self, run: F) -> Result<T, Error>
    where
        F: FnOnce(&mut tabs::Call<'_, &dyn Calls>) -> Result<T, Error>,
    {
        let ctx = self.host.own();
        let manager = cell::resolve(&ctx, ROOT, "/self/dev/tabs")?;
        let h = ctx.open(manager, Rights::READ.union(Rights::WRITE))?;
        let mut calls: &dyn Calls = &ctx;
        let result = run(&mut tabs::Call(&mut calls, h));
        ops::close(&ctx, h)?;
        result
    }

    fn split(&self) -> Rd {
        self.api(|call| {
            call.split(windows::Split {
                window: NONE,
                ask: empty(),
                axis: 1,
                before: false,
                size: 0,
            })
        })
        .unwrap()
    }

    fn view(&self, window: Rd) -> window::View {
        let ctx = self.host.own();
        let rd = cell::resolve(&ctx, window, "view").unwrap();
        decode(&ops::bytes(&ctx, rd).unwrap()).unwrap()
    }

    fn rows(&self, window: Rd) -> u64 {
        let ctx = self.host.own();
        let rd = ops::lookup(&ctx, window, "size").unwrap();
        decode::<window::Size>(&ops::bytes(&ctx, rd).unwrap()).unwrap().rows
    }

    fn focus(&self, window: Rd) {
        self.api(|call| {
            call.focus(windows::Focus { window, direction: String::new() })
        })
        .unwrap();
    }

    fn typed(&self, text: &str) {
        let ctx = self.host.own();
        let rd = cell::resolve(&ctx, ROOT, "/self/dev/input/keyboard").unwrap();
        let bytes = keys(text)
            .unwrap()
            .iter()
            .flat_map(|key| key.code().to_le_bytes())
            .collect();
        ops::put(&ctx, rd, bytes).unwrap();
        let current = self.api(read_current).unwrap();
        self.view(current.window);
    }

    fn source(&self, path: &str) -> Rd {
        cell::resolve(
            &self.host.own(),
            ROOT,
            &format!("/module/fs/root/{path}"),
        )
        .unwrap()
    }
}

fn read_current(
    call: &mut windows::Call<'_, &dyn Calls>,
) -> Result<windows::Current, Error> {
    call.current()
}

const fn empty() -> open::Ask {
    open::Ask {
        target: NONE,
        plugin: String::new(),
        name: String::new(),
        line: 0,
        locator: String::new(),
    }
}

#[test]
fn split_shares_one_buffer_with_independent_cursors_and_options() {
    let it = Windows::new("window-share");
    it.typed("jll");
    let second = it.split();
    let first = it.view(it.first);
    assert_eq!(it.view(second).over, first.over);
    assert_eq!(it.view(second).cursor, first.cursor);
    it.typed("j");
    assert_eq!(it.view(it.first).cursor, first.cursor);
    assert_ne!(it.view(second).cursor, first.cursor);
    it.typed("0iX<Esc>");
    let over = it.view(it.first).over;
    assert_eq!(
        ops::bytes(&it.host.own(), over).unwrap(),
        b"alpha\nbeta\nXgamma\ndelta\n"
    );
    assert_eq!(it.view(second).over, over);
}

#[test]
fn edit_replaces_only_one_of_two_contexts_on_the_same_editor() {
    let it = Windows::new("window-edit");
    let second = it.split();
    let original = it.view(it.first);
    it.typed(":edit b<CR>");
    assert_ne!(it.view(second).over, original.over);
    assert_eq!(it.view(it.first), original);
    it.focus(it.first);
    it.typed("ll");
    assert_eq!(it.view(it.first).cursor, 2);
    assert_eq!(it.view(second).cursor, 0);
}

#[test]
fn failed_open_after_context_preparation_preserves_binding_and_ask() {
    let it = Windows::new("window-refuse");
    let second = it.split();
    it.typed("jll");
    let before = it.api(|call| call.inspect(second)).unwrap();
    let view = it.view(second);
    let other = it.view(it.first);
    let ctx = it.host.own();
    let ask = cell::resolve(&ctx, second, "ask").unwrap();
    let old: open::Ask = decode(&ops::bytes(&ctx, ask).unwrap()).unwrap();
    let target = it.source("dir");
    let error = it.api(|call| {
        call.show(windows::Show {
            window: second,
            ask: open::Ask { target, plugin: "vim".into(), ..empty() },
        })
    });
    assert_eq!(error, Err(Error::Unsupported));
    assert_eq!(it.api(|call| call.inspect(second)).unwrap().view, before.view);
    assert_eq!(
        decode::<open::Ask>(&ops::bytes(&ctx, ask).unwrap()).unwrap(),
        old
    );
    assert_eq!(it.view(second), view);
    assert_eq!(it.view(it.first), other);
    it.typed("l");
    assert_eq!(it.view(second).cursor, view.cursor + 1);
}

fn context(
    it: &Windows,
    window: Rd,
) -> reovim_client_api::chrome::regions::Context {
    let ctx = it.host.own();
    let info = it.api(|call| call.inspect(window)).unwrap();
    decode(&ops::bytes(&ctx, info.context).unwrap()).unwrap()
}

fn options(
    it: &Windows,
    window: Rd,
) -> reovim_client_api::chrome::view_options::Values {
    use reovim_client_api::chrome::view_options;
    let rd = context(it, window).options;
    let ctx = it.host.own();
    let h = ctx.open(rd, Rights::READ).unwrap();
    let mut calls: &dyn Calls = &ctx;
    let result = view_options::Call(&mut calls, h).snapshot().unwrap();
    ops::close(&ctx, h).unwrap();
    result
}

#[test]
fn each_window_publishes_its_own_options_and_focus_ends_input_prefixes() {
    let it = Windows::new("window-facts");
    let second = it.split();
    it.typed(":set wrap scrolloff=2<CR>");
    assert!(options(&it, second).wrap);
    assert!(!options(&it, it.first).wrap);
    it.typed("d");
    it.view(it.first);
    it.focus(it.first);
    it.typed("l");
    let over = it.view(it.first).over;
    assert_eq!(
        ops::bytes(&it.host.own(), over).unwrap(),
        b"alpha\nbeta\ngamma\ndelta\n"
    );
    let old = context(&it, second);
    assert_eq!(ops::bytes(&it.host.own(), old.pending).unwrap(), b"");
    it.typed("vl");
    it.focus(second);
    let first = context(&it, it.first);
    assert_eq!(ops::bytes(&it.host.own(), first.mode).unwrap(), b"normal\n");
    assert_eq!(it.view(it.first).spans, []);
    it.typed("gv");
    assert_eq!(ops::bytes(&it.host.own(), old.mode).unwrap(), b"visual\n");
}

#[test]
fn passive_cursor_adjustment_and_undo_use_the_shared_history() {
    let it = Windows::new("window-undo");
    let second = it.split();
    it.focus(it.first);
    it.typed("iX<Esc>jlll");
    it.focus(second);
    it.typed("jjlu");
    assert_eq!(it.view(second).cursor, 0);
    assert_eq!(it.view(it.first).cursor, 9);
    let over = it.view(second).over;
    assert_eq!(
        ops::bytes(&it.host.own(), over).unwrap(),
        b"alpha\nbeta\ngamma\ndelta\n"
    );
    it.typed("jjlll");
    it.focus(it.first);
    it.typed(":1,3delete<CR>");
    assert_eq!(it.view(second).cursor, 0);
    assert_eq!(ops::bytes(&it.host.own(), over).unwrap(), b"delta\n");
}

#[test]
fn closing_retires_identity_and_only_keeps_the_requested_window() {
    let it = Windows::new("window-close");
    let second = it.split();
    let third = it.split();
    it.api(|call| call.only(it.first)).unwrap();
    let current = it.api(read_current).unwrap();
    assert_eq!(current.window, it.first);
    assert_eq!(it.api(|call| call.inspect(second)), Err(Error::Gone));
    assert_eq!(it.api(|call| call.inspect(third)), Err(Error::Gone));
    assert_eq!(it.api(|call| call.close(it.first)), Err(Error::Busy));
    assert_eq!(it.api(read_current).unwrap(), current);
    let replacement = it.split();
    assert_ne!(replacement, second);
    it.api(|call| call.close(replacement)).unwrap();
    assert_eq!(it.api(|call| call.inspect(replacement)), Err(Error::Gone));
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    assert_eq!(it.view(it.first).cursor, 0);
}

#[test]
fn plugins_cannot_bind_geometry_or_manage_owner_contexts() {
    let it = Windows::new("window-authority");
    let plugin = it.host.calls(ModuleId(999));
    let mut ctx: &dyn Calls = &plugin;
    let h = ctx.open(it.manager, Rights::WRITE).unwrap();
    assert_eq!(windows::Call(&mut ctx, h).geometry(NONE), Err(Error::Denied));
    ops::close(ctx, h).unwrap();
    let owner = cell::resolve(ctx, ROOT, "/self/vim/windows").unwrap();
    let h = ctx.open(owner, Rights::WRITE).unwrap();
    assert_eq!(
        window_owner::Call(&mut ctx, h).detach(it.first),
        Err(Error::Denied)
    );
    ops::close(ctx, h).unwrap();
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    assert_eq!(it.view(it.first).cursor, 0);
}

#[test]
fn returning_to_a_parked_editor_activates_the_focused_context() {
    let it = Windows::new("window-park");
    let second = it.split();
    it.focus(it.first);
    it.typed("d");
    it.api(|call| {
        call.show(windows::Show {
            window: it.first,
            ask: open::Ask { plugin: "cli".into(), ..empty() },
        })
    })
    .unwrap();
    let current = it.api(read_current).unwrap();
    assert_eq!(
        it.api(|call| call.split(windows::Split {
            window: it.first,
            ask: empty(),
            axis: 1,
            before: false,
            size: 0,
        })),
        Err(Error::Unsupported)
    );
    assert_eq!(it.api(read_current).unwrap(), current);
    it.focus(second);
    it.typed("j");
    it.focus(it.first);
    it.api(|call| {
        call.show(windows::Show {
            window: it.first,
            ask: open::Ask {
                target: it.source("a"),
                plugin: "vim".into(),
                ..empty()
            },
        })
    })
    .unwrap();
    it.typed("l");
    assert_eq!(it.view(it.first).cursor, 1);
    assert_eq!(it.view(second).cursor, 6);
    assert_eq!(
        ops::bytes(&it.host.own(), it.view(it.first).over).unwrap(),
        b"alpha\nbeta\ngamma\ndelta\n"
    );
}

#[test]
fn fit_collects_all_weight_pages_before_changing_the_tree() {
    use reovim_client_api::windows::tabs;
    let it = Windows::new("window-fit-pages");
    it.split();
    let third = it.split();
    let before = it.api(read_current).unwrap();
    let tab: tabs::Tab =
        decode(&ops::bytes(&it.host.own(), before.tab).unwrap()).unwrap();
    let root = it.api(|call| call.node(tab.root)).unwrap();
    let nested = it.api(|call| call.node(root.second)).unwrap();
    it.fitting.pages.replace(vec![
        geometry::Weights {
            items: vec![geometry::Weight {
                node: tab.root,
                share: 1,
                total: 79,
            }],
            next: tab.root,
        },
        geometry::Weights {
            items: vec![geometry::Weight {
                node: root.second,
                share: 1,
                total: 77,
            }],
            next: NONE,
        },
    ]);
    it.fitting.fail.set(true);
    assert_eq!(
        it.api(|call| call.fit(windows::Fit {
            window: third,
            axis: 1,
            size: 0,
        })),
        Err(Error::Busy)
    );
    assert_eq!(it.api(read_current).unwrap(), before);
    assert_eq!(it.api(|call| call.node(tab.root)).unwrap(), root);
    assert_eq!(it.api(|call| call.node(root.second)).unwrap(), nested);
    it.fitting.fail.set(false);
    let valid = it.fitting.pages.borrow()[1].clone();
    let duplicate = it.fitting.pages.borrow()[0].items.clone();
    it.fitting.pages.borrow_mut()[1].items = duplicate;
    assert_eq!(
        it.api(|call| call.fit(windows::Fit {
            window: third,
            axis: 1,
            size: 0,
        })),
        Err(Error::Invalid)
    );
    assert_eq!(it.api(read_current).unwrap(), before);
    it.fitting.pages.borrow_mut()[1] = valid;
    it.api(|call| call.fit(windows::Fit { window: third, axis: 1, size: 0 }))
        .unwrap();
    let root_after = it.api(|call| call.node(tab.root)).unwrap();
    let nested_after = it.api(|call| call.node(root.second)).unwrap();
    assert_eq!((root_after.share, root_after.total), (1, 79));
    assert_eq!((nested_after.share, nested_after.total), (1, 77));
    assert_eq!(root_after.first, root.first);
    assert_eq!(root_after.second, root.second);
    assert_eq!(nested_after.first, nested.first);
    assert_eq!(nested_after.second, nested.second);
}

#[test]
fn pending_save_keeps_its_input_context_until_completion() {
    let it = Windows::new("window-save-context");
    let source = SaveSource::new(b"before\n");
    it.rig.load("controlled", source.booted()).unwrap();
    let target =
        cell::resolve(&it.host.own(), ROOT, "/module/controlled/file").unwrap();
    it.api(|call| {
        call.show(windows::Show {
            window: it.first,
            ask: open::Ask { target, plugin: "vim".into(), ..empty() },
        })
    })
    .unwrap();
    let second = it.split();
    it.typed("ix<Esc>:w<CR>");
    assert!(source.started());
    let before = it.api(read_current).unwrap();
    assert_eq!(
        it.api(|call| call.focus(windows::Focus {
            window: it.first,
            direction: String::new(),
        })),
        Err(Error::Busy)
    );
    assert_eq!(
        it.api(|call| call.show(windows::Show {
            window: second,
            ask: open::Ask {
                target: it.source("b"),
                plugin: "vim".into(),
                ..empty()
            },
        })),
        Err(Error::Busy)
    );
    it.editor.line(&it.host.own(), "edit b").unwrap();
    it.view(second);
    let refused = "E788: Not allowed to edit another buffer now";
    assert_eq!(it.editor.message(), refused);
    assert_eq!(it.api(|call| call.close(second)), Err(Error::Busy));
    assert_eq!(it.api(read_current).unwrap(), before);
    source.complete(Ok(()));
    it.view(second);
    assert_eq!(it.editor.message(), refused);
    it.focus(it.first);
    assert_eq!(source.bytes(), b"xbefore\n");
    assert_eq!(it.view(it.first).over, it.view(second).over);
}

#[test]
fn fresh_snapshot_leaves_pending_operator_and_queued_input_untouched() {
    let it = Windows::new("window-snapshot");
    let second = it.split();
    it.typed("jld");
    let ctx = it.host.own();
    let info = it.api(|call| call.inspect(second)).unwrap();
    let snapshot =
        cell::resolve(&ctx, ops::parent(&ctx, info.view).unwrap(), "snapshot")
            .unwrap();
    assert_eq!(ctx.open(snapshot, Rights::WRITE), Err(Error::Denied));
    let keyboard =
        cell::resolve(&ctx, ROOT, "/self/dev/input/keyboard").unwrap();
    let press = keys("d").unwrap()[0].code().to_le_bytes().to_vec();
    ops::put(&ctx, keyboard, press).unwrap();
    let fresh: window::View =
        decode(&ops::bytes(&ctx, snapshot).unwrap()).unwrap();
    assert_eq!(fresh.cursor, 7);
    let facts = context(&it, second);
    assert_eq!(ops::bytes(&ctx, facts.pending).unwrap(), b"d");
    assert_eq!(
        ops::bytes(&ctx, fresh.over).unwrap(),
        b"alpha\nbeta\ngamma\ndelta\n"
    );
    it.view(second);
    assert_eq!(ops::bytes(&ctx, fresh.over).unwrap(), b"alpha\ngamma\ndelta\n");
    assert_eq!(it.view(it.first).cursor, 0);
}

#[test]
fn tui_draws_shared_text_and_independent_cursors_in_two_columns() {
    use reovim_client_tui::Step;
    let (it, mut tui) = Windows::with_tui("window-tui-columns");
    let second = it.split();
    tui.tick().unwrap();
    let frame = tui.frame(80, 23).unwrap();
    let (left, right) = frame.lines[0].split_once('│').unwrap();
    assert_eq!(left.trim_end(), "alpha");
    assert_eq!(right.trim_end(), "alpha");
    assert_eq!(frame.cursor, (0, 40));
    reovim_rig::typed(&mut tui, "jll");
    assert_eq!(tui.frame(80, 23).unwrap().cursor, (1, 42));
    assert_eq!(it.view(it.first).cursor, 0);
    it.focus(it.first);
    tui.tick().unwrap();
    reovim_rig::typed(&mut tui, "iX<Esc>");
    let frame = tui.frame(80, 23).unwrap();
    let (left, right) = frame.lines[0].split_once('│').unwrap();
    assert_eq!(left.trim_end(), "Xalpha");
    assert_eq!(right.trim_end(), "Xalpha");
    assert_eq!(it.view(second).cursor, 9);
    assert_eq!(tui.tick().unwrap(), Step::Same);
}

#[test]
fn tui_focus_uses_fresh_cursor_projection_and_retires_closed_panes() {
    let (it, mut tui) = Windows::with_tui("window-tui-neighbours");
    let text = "line\n".repeat(80);
    it.rig.file("long", text.as_bytes());
    it.typed(":edit long<CR>");
    let right = it.split();
    let lower = it
        .api(|call| {
            call.split(windows::Split {
                window: right,
                ask: empty(),
                axis: 2,
                before: false,
                size: 0,
            })
        })
        .unwrap();
    it.focus(it.first);
    tui.tick().unwrap();
    it.typed("gg2j");
    it.api(|call| {
        call.focus(windows::Focus {
            window: it.first,
            direction: "right".into(),
        })
    })
    .unwrap();
    assert_eq!(it.api(read_current).unwrap().window, right);
    it.focus(it.first);
    it.typed("gg17j");
    it.api(|call| {
        call.focus(windows::Focus {
            window: it.first,
            direction: "right".into(),
        })
    })
    .unwrap();
    assert_eq!(it.api(read_current).unwrap().window, lower);
    tui.tick().unwrap();
    let frame = tui.frame(80, 23).unwrap();
    assert!(frame.cursor.0 >= 11);
    it.api(|call| call.close(lower)).unwrap();
    tui.tick().unwrap();
    assert_eq!(it.api(|call| call.inspect(lower)), Err(Error::Gone));
    let frame = tui.frame(80, 23).unwrap();
    assert!(frame.lines.iter().all(|line| !line.contains('─')));
}

#[test]
fn tui_clips_unicode_and_window_local_gutters_at_the_separator() {
    let (it, mut tui) = Windows::with_tui("window-tui-unicode");
    it.rig.file("unicode", "你e\u{301}\talpha\nlast\n".as_bytes());
    it.typed(":edit unicode<CR>");
    let second = it.split();
    tui.tick().unwrap();
    reovim_rig::typed(&mut tui, ":set number<CR>");
    let frame = tui.frame(80, 23).unwrap();
    let (left, right) = frame.lines[0].split_once('│').unwrap();
    assert!(left.starts_with("你e\u{301}"));
    assert_eq!(left.chars().map(reovim_client_tui::width).sum::<usize>(), 39);
    assert!(right.starts_with("  1 你e\u{301}"), "{right:?}");
    assert!(options(&it, second).number);
    assert!(!options(&it, it.first).number);
    assert_eq!(frame.cursor.1, 44);
}

#[test]
fn tui_caches_different_buffers_and_closes_the_departed_context() {
    let (it, mut tui) = Windows::with_tui("window-tui-buffers");
    let second = it.split();
    tui.tick().unwrap();
    reovim_rig::typed(&mut tui, ":edit b<CR>");
    let frame = tui.frame(80, 23).unwrap();
    let (left, right) = frame.lines[0].split_once('│').unwrap();
    assert_eq!(left.trim_end(), "alpha");
    assert_eq!(right.trim_end(), "other");
    let other = it.view(second).over;
    it.focus(it.first);
    tui.tick().unwrap();
    reovim_rig::typed(&mut tui, "iX<Esc>");
    let frame = tui.frame(80, 23).unwrap();
    let (left, right) = frame.lines[0].split_once('│').unwrap();
    assert_eq!(left.trim_end(), "Xalpha");
    assert_eq!(right.trim_end(), "other");
    assert_eq!(ops::bytes(&it.host.own(), other).unwrap(), b"other\n");
    it.api(|call| call.close(second)).unwrap();
    tui.tick().unwrap();
    let frame = tui.frame(80, 23).unwrap();
    assert_eq!(frame.lines[0], "Xalpha");
    assert_eq!(it.api(|call| call.inspect(second)), Err(Error::Gone));
}

#[test]
fn four_panes_share_edits_and_focus_restores_the_tree_after_zoom() {
    use reovim_client_tui::Step;
    let (it, mut tui) = Windows::with_tui("window-tui-four");
    let right = it.split();
    it.api(|call| {
        call.split(windows::Split {
            window: right,
            ask: empty(),
            axis: 2,
            before: false,
            size: 0,
        })
    })
    .unwrap();
    let lower = it
        .api(|call| {
            call.split(windows::Split {
                window: it.first,
                ask: empty(),
                axis: 2,
                before: false,
                size: 0,
            })
        })
        .unwrap();
    tui.tick().unwrap();
    reovim_rig::typed(&mut tui, "iX<Esc>");
    let frame = tui.frame(80, 23).unwrap();
    for row in [0, 11] {
        let (left, right) = frame.lines[row].split_once('│').unwrap();
        assert_eq!(left.trim_end(), "Xalpha");
        assert_eq!(right.trim_end(), "Xalpha");
    }
    assert_eq!(tui.tick().unwrap(), Step::Same);
    it.api(|call| call.zoom(lower)).unwrap();
    let frame = tui.frame(80, 23).unwrap();
    assert_eq!(frame.lines[0], "Xalpha");
    assert!(frame.lines.iter().all(|line| !line.contains('│')));
    it.focus(it.first);
    let frame = tui.frame(80, 23).unwrap();
    assert!(frame.lines[0].contains('│'));
    assert_eq!(frame.cursor, (0, 0));
}

#[test]
fn failed_split_weight_pages_preserve_the_live_input_transaction() {
    use reovim_client_api::windows::tabs;
    let it = Windows::new("window-split-pages");
    it.split();
    it.typed("d");
    let before = it.api(read_current).unwrap();
    let tab: tabs::Tab =
        decode(&ops::bytes(&it.host.own(), before.tab).unwrap()).unwrap();
    let root = it.api(|call| call.node(tab.root)).unwrap();
    let source = root.second;
    it.fitting.pages.replace(vec![
        geometry::Weights {
            items: vec![geometry::Weight { node: source, share: 1, total: 2 }],
            next: source,
        },
        geometry::Weights {
            items: vec![geometry::Weight {
                node: tab.root,
                share: 1,
                total: 2,
            }],
            next: NONE,
        },
    ]);
    it.fitting.fail.set(true);
    assert_eq!(
        it.api(|call| call.split(windows::Split {
            window: NONE,
            ask: empty(),
            axis: 1,
            before: false,
            size: 0,
        })),
        Err(Error::Busy)
    );
    assert_eq!(it.api(read_current).unwrap(), before);
    let facts = context(&it, before.window);
    assert_eq!(ops::bytes(&it.host.own(), facts.pending).unwrap(), b"d");
    it.fitting.fail.set(false);
    it.fitting.pages.borrow_mut()[1].items[0].total = 0;
    assert_eq!(
        it.api(|call| call.split(windows::Split {
            window: NONE,
            ask: empty(),
            axis: 1,
            before: false,
            size: 0,
        })),
        Err(Error::Invalid)
    );
    assert_eq!(it.api(read_current).unwrap(), before);
    assert_eq!(ops::bytes(&it.host.own(), facts.pending).unwrap(), b"d");
    it.typed("d");
    assert_eq!(
        ops::bytes(&it.host.own(), it.view(before.window).over).unwrap(),
        b"beta\ngamma\ndelta\n"
    );
}

#[test]
fn quit_closes_one_window_and_write_quit_waits_for_its_save() {
    let (it, mut tui) = Windows::with_tui("window-quit-save");
    common::completed(&it.host, &mut tui, "ix<Esc><C-w>v:q<CR>");
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    assert_eq!(
        ops::bytes(&it.host.own(), it.view(it.first).over).unwrap(),
        b"xalpha\nbeta\ngamma\ndelta\n"
    );
    common::completed(&it.host, &mut tui, "<C-w>v:wq<CR>");
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    assert_eq!(it.rig.disk("a"), b"xalpha\nbeta\ngamma\ndelta\n");
    assert!(matches!(
        tui.tick().unwrap(),
        reovim_client_tui::Step::Same | reovim_client_tui::Step::Changed
    ));
}

#[test]
fn split_paths_use_shared_buffers_locators_and_named_scratch_drafts() {
    let (it, mut tui) = Windows::with_tui("window-command-paths");
    let original = it.view(it.first).over;
    common::completed(&it.host, &mut tui, ":vsplit b:1<CR>");
    let second = it.api(read_current).unwrap().window;
    let view = it.view(second);
    assert_ne!(view.over, original);
    assert_eq!(ops::bytes(&it.host.own(), view.over).unwrap(), b"other\n");
    assert_eq!(view.cursor, 0);
    common::completed(&it.host, &mut tui, ":split #<CR>");
    let shared = it.api(read_current).unwrap().window;
    assert_eq!(it.view(shared).over, original);
    common::completed(&it.host, &mut tui, ":new new file<CR>");
    let fresh = it.api(read_current).unwrap().window;
    assert_ne!(it.view(fresh).over, original);
    assert_eq!(ops::bytes(&it.host.own(), it.view(fresh).over).unwrap(), b"");
    assert!(!it.rig.dir().join("new file").exists());
    assert!(tui.frame(80, 23).unwrap().status.starts_with("new file  1:1"));
}

#[test]
fn refused_new_window_removes_only_its_fresh_scratch() {
    let (it, mut tui) = Windows::with_tui("window-new-refused");
    common::completed(&it.host, &mut tui, "ix<Esc>");
    tui.frame(2, 23).unwrap();
    let ctx = it.host.own();
    let list = cell::resolve(&ctx, ROOT, "/self/dev/buffers").unwrap();
    let before = ops::children(&ctx, list).unwrap();
    common::completed(&it.host, &mut tui, ":vnew<CR>");
    assert_eq!(ops::children(&ctx, list).unwrap(), before);
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    assert_eq!(
        ops::bytes(&ctx, it.view(it.first).over).unwrap(),
        b"xalpha\nbeta\ngamma\ndelta\n"
    );
    assert!(tui.frame(2, 23).unwrap().status.contains("E36"));
}

fn queued(it: &Windows, text: &str) {
    let ctx = it.host.own();
    let rd = cell::resolve(&ctx, ROOT, "/self/dev/input/keyboard").unwrap();
    let bytes = keys(text)
        .unwrap()
        .iter()
        .flat_map(|key| key.code().to_le_bytes())
        .collect();
    ops::put(&ctx, rd, bytes).unwrap();
}

#[test]
fn queued_screen_motion_uses_the_new_split_width() {
    let (it, mut tui) = Windows::with_tui("window-queued-screen-row");
    it.rig.file("long", format!("{}\n", "x".repeat(120)).as_bytes());
    common::completed(
        &it.host,
        &mut tui,
        ":edit long<CR>:set wrap noscrollbar<CR>",
    );
    tui.frame(80, 23).unwrap();
    queued(&it, "<C-w>vgj");
    tui.tick().unwrap();
    let frame = tui.frame(80, 23).unwrap();
    let active = it.api(read_current).unwrap().window;
    let ctx = it.host.own();
    let size: window::Size = decode(
        &ops::bytes(&ctx, cell::resolve(&ctx, active, "size").unwrap())
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        it.view(active).cursor,
        size.cols,
        "size={size:?} cursor={:?}",
        frame.cursor
    );
    assert_eq!(frame.cursor, (1, 1));
    common::completed(&it.host, &mut tui, "gg0");
    queued(&it, "20<C-w>|gj");
    tui.tick().unwrap();
    assert_eq!(it.view(active).cursor, 20);
    assert_eq!(tui.frame(80, 23).unwrap().cursor, (1, 1));
}

#[test]
fn queued_input_follows_focus_into_a_different_plugin_once() {
    let (it, mut tui) = Windows::with_tui("window-queued-plugin-focus");
    common::completed(&it.host, &mut tui, "<C-w>v:cli!<CR>");
    it.focus(it.first);
    tui.tick().unwrap();
    queued(&it, "<C-w>wabc");
    tui.tick().unwrap();
    let active = it.api(read_current).unwrap().window;
    let text = ops::bytes(&it.host.own(), it.view(active).over).unwrap();
    assert!(text.ends_with(b"> abc"), "{text:?}");
    let frame = tui.frame(80, 23).unwrap();
    assert!(
        frame.lines.iter().any(|line| {
            line.split('│').next().unwrap().trim_end().ends_with("> abc")
        }),
        "{:?}",
        frame.lines
    );
    it.focus(it.first);
    tui.tick().unwrap();
    assert_eq!(
        ops::bytes(&it.host.own(), it.view(it.first).over).unwrap(),
        b"alpha\nbeta\ngamma\ndelta\n"
    );
}

#[test]
fn window_keys_end_visual_and_undo_moves_only_the_invoking_cursor() {
    let (it, mut tui) = Windows::with_tui("window-key-focus-undo");
    common::completed(&it.host, &mut tui, "<C-w>viX<Esc>jlll");
    let edited = it.api(read_current).unwrap().window;
    common::completed(&it.host, &mut tui, "<C-w>wjjlu");
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    assert_eq!(it.view(it.first).cursor, 0);
    assert_eq!(it.view(edited).cursor, 9);
    assert_eq!(
        ops::bytes(&it.host.own(), it.view(edited).over).unwrap(),
        b"alpha\nbeta\ngamma\ndelta\n"
    );
    common::completed(&it.host, &mut tui, "vll<C-w>w");
    assert_eq!(it.api(read_current).unwrap().window, edited);
    assert_eq!(it.view(it.first).cursor, 2);
    let ctx = it.host.own();
    let current: reovim_client_api::chrome::regions::Context = decode(
        &ops::bytes(&ctx, cell::resolve(&ctx, edited, "context").unwrap())
            .unwrap(),
    )
    .unwrap();
    assert_eq!(ops::bytes(&ctx, current.mode).unwrap(), b"normal\n");
}

#[test]
fn invalid_split_targets_preserve_focus_and_source() {
    let (it, mut tui) = Windows::with_tui("window-key-refusals");
    common::completed(&it.host, &mut tui, ":split #<CR>");
    assert!(tui.frame(80, 23).unwrap().status.contains("E23"));
    common::completed(&it.host, &mut tui, ":vsplit dir<CR>");
    assert!(tui.frame(80, 23).unwrap().status.contains("E17"));
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    assert_eq!(
        ops::bytes(&it.host.own(), it.view(it.first).over).unwrap(),
        b"alpha\nbeta\ngamma\ndelta\n"
    );
}

#[test]
fn distinct_buffers_settle_after_composition_and_new_window_close() {
    use reovim_client_tui::Step;
    let (it, mut tui) = Windows::with_tui("window-distinct-idle");
    common::completed(&it.host, &mut tui, ":vnew<CR>");
    let frame = tui.frame(80, 23).unwrap();
    let (left, right) = frame.lines[0].split_once('│').unwrap();
    assert_eq!(left.trim_end(), "");
    assert_eq!(right.trim_end(), "alpha");
    assert_eq!(tui.tick().unwrap(), Step::Same);
    common::completed(&it.host, &mut tui, ":close<CR>");
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    assert_eq!(tui.frame(80, 23).unwrap().lines[0], "alpha");
    assert_eq!(tui.tick().unwrap(), Step::Same);
}

#[test]
fn focus_transfer_preserves_stamps_and_independent_observers() {
    use reovim_client_api::keyboard;
    let (it, mut tui) = Windows::with_tui("window-input-stamps");
    common::completed(&it.host, &mut tui, "<C-w>v");
    let ctx = it.host.own();
    let target = cell::resolve(&ctx, it.first, "input/keyboard").unwrap();
    let target = ctx.open(target, Rights::READ).unwrap();
    let global = cell::resolve(&ctx, ROOT, "/self/dev/input/keyboard").unwrap();
    let global = ctx.open(global, Rights::READ).unwrap();
    queued(&it, "<C-w>wiXX<Esc>");
    let mut originals: Vec<keyboard::Press> = Vec::new();
    while let Ok(bytes) = ops::read(&ctx, global, 0, 1024) {
        originals.push(decode(&bytes).unwrap());
    }
    tui.tick().unwrap();
    for original in &originals[2..] {
        let received: keyboard::Press =
            decode(&ops::read(&ctx, target, 0, 1024).unwrap()).unwrap();
        assert_eq!(&received, original);
    }
    assert_eq!(ops::read(&ctx, target, 0, 1024), Err(Error::Busy));
    assert_eq!(
        ops::bytes(&ctx, it.view(it.first).over).unwrap(),
        b"XXalpha\nbeta\ngamma\ndelta\n"
    );
    assert_eq!(tui.tick().unwrap(), reovim_client_tui::Step::Same);
    ops::close(&ctx, global).unwrap();
    ops::close(&ctx, target).unwrap();
}

#[test]
fn macro_input_stays_in_the_session_across_window_focus() {
    let (it, mut tui) = Windows::with_tui("window-macro-focus");
    common::completed(&it.host, &mut tui, "<C-w>vqa<C-w>wix<Esc>q");
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    common::completed(&it.host, &mut tui, "u@a");
    assert_ne!(it.api(read_current).unwrap().window, it.first);
    assert_eq!(
        ops::bytes(&it.host.own(), it.view(it.first).over).unwrap(),
        b"xalpha\nbeta\ngamma\ndelta\n"
    );
}

#[test]
fn changing_modern_owners_finishes_the_departing_input_context() {
    use reovim_client_api::chrome::regions::Context;
    let (it, mut tui) = Windows::with_tui("window-modern-owners");
    common::completed(&it.host, &mut tui, "<C-w>v");
    let other = it.api(read_current).unwrap().window;
    it.api(|call| {
        call.show(windows::Show {
            window: other,
            ask: open::Ask { plugin: "other".into(), ..empty() },
        })
    })
    .unwrap();
    it.focus(it.first);
    common::completed(&it.host, &mut tui, "V");
    let ctx = it.host.own();
    let context: Context = decode(
        &ops::bytes(&ctx, cell::resolve(&ctx, it.first, "context").unwrap())
            .unwrap(),
    )
    .unwrap();
    assert_eq!(ops::bytes(&ctx, context.mode).unwrap(), b"visual line\n");
    it.focus(other);
    assert_eq!(ops::bytes(&ctx, context.mode).unwrap(), b"normal\n");
    it.focus(it.first);
    common::completed(&it.host, &mut tui, "d");
    assert_eq!(ops::bytes(&ctx, context.pending).unwrap(), b"d");
    it.focus(other);
    assert_eq!(ops::bytes(&ctx, context.pending).unwrap(), b"");
}

#[test]
fn only_refuses_a_pending_save_before_retiring_any_window() {
    use reovim_sdk::dynamic::Value;
    let (it, mut tui) = Windows::with_tui("window-only-pending-save");
    let source = SaveSource::new(b"before\n");
    it.rig.load("controlled", source.booted()).unwrap();
    let ctx = it.host.own();
    let target = cell::resolve(&ctx, ROOT, "/module/controlled/file").unwrap();
    it.api(|call| {
        call.show(windows::Show {
            window: it.first,
            ask: open::Ask { target, plugin: "vim".into(), ..empty() },
        })
    })
    .unwrap();
    let kept = it.split();
    it.api(|call| {
        call.show(windows::Show {
            window: kept,
            ask: open::Ask { plugin: "other".into(), ..empty() },
        })
    })
    .unwrap();
    it.focus(it.first);
    common::completed(&it.host, &mut tui, "ix<Esc>");
    it.focus(kept);
    common::command(&ctx, "write", vec![("path", Value::Utf8(String::new()))]);
    assert!(source.started());
    let before = it.api(read_current).unwrap();
    let message = it.editor.message();
    assert_eq!(it.api(|call| call.only(kept)), Err(Error::Busy));
    assert_eq!(it.editor.message(), message);
    assert_eq!(it.api(read_current).unwrap(), before);
    let writer = it.api(|call| call.inspect(it.first)).unwrap();
    let keep = it.api(|call| call.inspect(kept)).unwrap();
    let refused = common::try_command(&ctx, "/self/other", "only", vec![]);
    assert_eq!(
        refused.unwrap(),
        "E565: Not allowed to change text or change window"
    );
    assert_eq!(it.api(read_current).unwrap(), before);
    assert_eq!(it.api(|call| call.inspect(it.first)).unwrap(), writer);
    assert_eq!(it.api(|call| call.inspect(kept)).unwrap(), keep);
    source.complete(Ok(()));
    it.view(it.first);
    assert_eq!(source.bytes(), b"xbefore\n");
}

#[test]
fn tabs_retain_split_trees_focus_and_window_contexts() {
    let it = Windows::new("tabs-retained-layout");
    let initial = it.api(read_current).unwrap().tab;
    let second = it.split();
    it.typed("jx");
    let before = it.tabs(|call| call.inspect(initial)).unwrap();
    let root = it.api(|call| call.node(before.root)).unwrap();
    let view = it.view(second);
    let added = it.tabs(|call| call.create(empty())).unwrap();
    let created = it.api(read_current).unwrap();
    assert_eq!(created.tab, added);
    assert_ne!(created.window, second);
    assert_eq!(it.api(|call| call.inspect(second)).unwrap().tab, initial);
    assert_eq!(
        it.api(|call| call.focus(windows::Focus {
            window: second,
            direction: String::new(),
        })),
        Err(Error::Invalid)
    );
    it.tabs(|call| call.select(initial)).unwrap();
    assert_eq!(it.api(read_current).unwrap().window, second);
    let restored = it.tabs(|call| call.inspect(initial)).unwrap();
    assert_eq!(restored.root, before.root);
    assert_eq!(restored.focused, before.focused);
    let after = it.api(|call| call.node(restored.root)).unwrap();
    assert_eq!(
        (after.axis, after.first, after.second),
        (root.axis, root.first, root.second)
    );
    assert_eq!(it.view(second), view);
    it.api(|call| call.only(second)).unwrap();
    assert!(it.tabs(|call| call.inspect(added)).is_ok());
    assert!(it.api(|call| call.inspect(created.window)).is_ok());
    it.tabs(|call| call.select(added)).unwrap();
    it.api(|call| call.close(created.window)).unwrap();
    assert_eq!(it.api(read_current).unwrap().tab, initial);
    assert_eq!(it.tabs(|call| call.inspect(added)), Err(Error::Gone));
    assert_eq!(it.tabs(|call| call.close(initial)), Err(Error::Busy));
}

#[test]
fn tab_move_changes_enumeration_without_replacing_identities() {
    let it = Windows::new("tabs-order");
    let first = it.api(read_current).unwrap().tab;
    let second = it.tabs(|call| call.create(empty())).unwrap();
    let third = it.tabs(|call| call.create(empty())).unwrap();
    let ctx = it.host.own();
    let manager = cell::resolve(&ctx, ROOT, "/self/dev/tabs").unwrap();
    it.tabs(|call| call.r#move(tabs::Move { tab: third, index: 0 })).unwrap();
    assert_eq!(
        ops::children(&ctx, manager).unwrap(),
        vec![third, first, second]
    );
    it.tabs(|call| call.r#move(tabs::Move { tab: third, index: u64::MAX }))
        .unwrap();
    assert_eq!(
        ops::children(&ctx, manager).unwrap(),
        vec![first, second, third]
    );
    it.tabs(|call| call.only(second)).unwrap();
    assert_eq!(ops::children(&ctx, manager).unwrap(), vec![second]);
    assert_eq!(it.api(read_current).unwrap().tab, second);
    assert_eq!(it.tabs(|call| call.inspect(first)), Err(Error::Gone));
    assert_eq!(it.tabs(|call| call.inspect(third)), Err(Error::Gone));
}

#[test]
fn tab_group_retirement_preflights_pending_saves_before_any_change() {
    use reovim_sdk::dynamic::Value;
    let (it, mut tui) = Windows::with_tui("tabs-pending-save");
    let source = SaveSource::new(b"before\n");
    it.rig.load("controlled", source.booted()).unwrap();
    let ctx = it.host.own();
    let target = cell::resolve(&ctx, ROOT, "/module/controlled/file").unwrap();
    it.api(|call| {
        call.show(windows::Show {
            window: it.first,
            ask: open::Ask { target, plugin: "vim".into(), ..empty() },
        })
    })
    .unwrap();
    common::completed(&it.host, &mut tui, "ix<Esc>");
    let writer_tab = it.api(read_current).unwrap().tab;
    let kept = it
        .tabs(|call| {
            call.create(open::Ask { plugin: "other".into(), ..empty() })
        })
        .unwrap();
    it.tabs(|call| call.select(writer_tab)).unwrap();
    common::command(&ctx, "write", vec![("path", Value::Utf8(String::new()))]);
    assert!(source.started());
    let before = it.api(read_current).unwrap();
    let writer = it.tabs(|call| call.inspect(writer_tab)).unwrap();
    let manager = cell::resolve(&ctx, ROOT, "/self/dev/tabs").unwrap();
    assert_eq!(it.tabs(|call| call.only(kept)), Err(Error::Busy));
    assert_eq!(it.tabs(|call| call.close(writer_tab)), Err(Error::Busy));
    assert_eq!(it.api(read_current).unwrap(), before);
    assert_eq!(it.tabs(|call| call.inspect(writer_tab)).unwrap(), writer);
    assert_eq!(ops::children(&ctx, manager).unwrap(), vec![writer_tab, kept]);
    assert!(it.api(|call| call.inspect(it.first)).is_ok());
    source.complete(Ok(()));
    it.view(it.first);
    assert_eq!(source.bytes(), b"xbefore\n");
    it.tabs(|call| call.only(kept)).unwrap();
    assert_eq!(it.tabs(|call| call.inspect(writer_tab)), Err(Error::Gone));
}

#[test]
fn tui_switches_tabs_without_retiring_the_hidden_layout() {
    let (it, mut tui) = Windows::with_tui("tabs-tui-retained");
    common::completed(&it.host, &mut tui, "<C-w>v");
    let first = it.api(read_current).unwrap();
    let added = it
        .tabs(|call| {
            call.create(open::Ask {
                target: it.source("b"),
                plugin: "vim".into(),
                ..empty()
            })
        })
        .unwrap();
    common::completed(&it.host, &mut tui, "iX<Esc>");
    let created = it.api(read_current).unwrap();
    let frame = tui.frame(80, 23).unwrap();
    assert!(frame.lines.iter().any(|line| line.trim_end() == "Xother"));
    it.tabs(|call| call.select(first.tab)).unwrap();
    let frame = tui.frame(80, 23).unwrap();
    assert!(frame.lines.iter().any(|line| line.contains("│alpha")));
    assert_eq!(it.api(read_current).unwrap().window, first.window);
    assert_eq!(
        ops::bytes(&it.host.own(), it.view(it.first).over).unwrap(),
        b"alpha\nbeta\ngamma\ndelta\n"
    );
    it.tabs(|call| call.select(added)).unwrap();
    let frame = tui.frame(80, 23).unwrap();
    assert!(frame.lines.iter().any(|line| line.trim_end() == "Xother"));
    assert_eq!(it.api(read_current).unwrap().window, created.window);
}

#[test]
fn geometry_cannot_change_an_inactive_tabs_split_weights() {
    let it = Windows::new("tabs-cross-geometry");
    let first = it.api(read_current).unwrap().tab;
    it.split();
    let root = it.tabs(|call| call.inspect(first)).unwrap().root;
    let before = it.api(|call| call.node(root)).unwrap();
    it.tabs(|call| call.create(empty())).unwrap();
    it.fitting.pages.replace(vec![geometry::Weights {
        items: vec![geometry::Weight { node: root, share: 1, total: 3 }],
        next: NONE,
    }]);
    let current = it.api(read_current).unwrap();
    assert_eq!(it.api(|call| call.equalize(NONE)), Err(Error::Invalid));
    assert_eq!(it.api(read_current).unwrap(), current);
    let after = it.api(|call| call.node(root)).unwrap();
    assert_eq!(
        (after.first, after.second, after.share, after.total),
        (before.first, before.second, before.share, before.total)
    );
}

#[test]
fn queued_input_crosses_tab_selection_once_and_keeps_hidden_text() {
    let (it, mut tui) = Windows::with_tui("tabs-queued-input");
    let first = it.api(read_current).unwrap();
    common::completed(&it.host, &mut tui, ":tabnew b<CR>");
    let second = it.api(read_current).unwrap();
    common::completed(&it.host, &mut tui, "gT");
    assert_eq!(it.api(read_current).unwrap().tab, first.tab);
    queued(&it, "gtix<Esc>");
    tui.tick().unwrap();
    common::settled(&it.host, &mut tui);
    assert_eq!(it.api(read_current).unwrap().tab, second.tab);
    assert_eq!(
        ops::bytes(&it.host.own(), it.view(second.window).over).unwrap(),
        b"xother\n"
    );
    assert_eq!(
        ops::bytes(&it.host.own(), it.view(first.window).over).unwrap(),
        b"alpha\nbeta\ngamma\ndelta\n"
    );
    assert_eq!(tui.tick().unwrap(), reovim_client_tui::Step::Same);
}

#[test]
fn queued_input_follows_a_tab_into_the_cli_context() {
    let (it, mut tui) = Windows::with_tui("tabs-queued-cli");
    let first = it.api(read_current).unwrap();
    let cli = it
        .tabs(|call| call.create(open::Ask { plugin: "cli".into(), ..empty() }))
        .unwrap();
    let cli_window = it.api(read_current).unwrap().window;
    it.tabs(|call| call.select(first.tab)).unwrap();
    tui.tick().unwrap();
    queued(&it, "gtabc");
    tui.tick().unwrap();
    common::settled(&it.host, &mut tui);
    assert_eq!(it.api(read_current).unwrap().tab, cli);
    let bytes = ops::bytes(&it.host.own(), it.view(cli_window).over).unwrap();
    assert!(bytes.ends_with(b"> abc"), "{bytes:?}");
    assert_eq!(
        ops::bytes(&it.host.own(), it.view(first.window).over).unwrap(),
        b"alpha\nbeta\ngamma\ndelta\n"
    );
}

#[test]
fn quit_and_close_use_tab_lifecycle_before_final_window_policy() {
    use reovim_client_tui::Step;
    let (it, mut tui) = Windows::with_tui("tabs-final-quit");
    let first = it.api(read_current).unwrap().tab;
    common::completed(&it.host, &mut tui, ":tabnew b<CR>");
    assert!(!matches!(
        common::completed(&it.host, &mut tui, ":q<CR>"),
        Step::Quit(_)
    ));
    assert_eq!(it.api(read_current).unwrap().tab, first);
    common::completed(&it.host, &mut tui, ":tabnew b<CR><C-w>c");
    assert_eq!(it.api(read_current).unwrap().tab, first);
    common::completed(&it.host, &mut tui, ":tabclose<CR>");
    assert!(tui.frame(80, 23).unwrap().status.contains("E784"));
    common::completed(&it.host, &mut tui, "<C-w>c");
    assert!(tui.frame(80, 23).unwrap().status.contains("E444"));
    assert!(matches!(
        common::completed(&it.host, &mut tui, ":q<CR>"),
        Step::Quit(0)
    ));
}

#[test]
fn default_tabline_uses_shared_showtabline_and_nvim_labels() {
    let (it, mut tui) = Windows::with_tui("tabs-default-header");
    assert_eq!(tui.frame(80, 23).unwrap().lines[0].trim_end(), "alpha");
    common::completed(&it.host, &mut tui, ":tabnew b<CR><C-w>v");
    let row = tui.frame(80, 23).unwrap().lines[0].clone();
    assert!(row.starts_with(" a  2 b "), "{row:?}");
    assert!(row.ends_with('X'), "{row:?}");
    common::completed(&it.host, &mut tui, "ix<Esc>");
    let row = tui.frame(80, 23).unwrap().lines[0].clone();
    assert!(row.starts_with(" a  2+ b "), "{row:?}");
    let ctx = it.host.own();
    let option =
        cell::resolve(&ctx, ROOT, "/self/dev/display/0/options/showtabline")
            .unwrap();
    common::completed(&it.host, &mut tui, ":set nu showtabline=0<CR>");
    assert_eq!(ops::bytes(&ctx, option).unwrap(), b"0\n");
    assert!(!tui.frame(80, 23).unwrap().lines[0].starts_with(" a "));
    common::completed(&it.host, &mut tui, ":set showtabline=2<CR>:tabonly<CR>");
    let row = tui.frame(80, 23).unwrap().lines[0].clone();
    assert!(row.starts_with(" 2+ b "), "{row:?}");
    assert!(!row.ends_with('X'), "{row:?}");
    common::completed(&it.host, &mut tui, ":set showtabline=3<CR>");
    assert_eq!(ops::bytes(&ctx, option).unwrap(), b"2\n");
    assert!(tui.frame(80, 23).unwrap().status.contains("E474"));
    common::completed(&it.host, &mut tui, ":set showtabline?<CR>");
    assert!(tui.frame(80, 23).unwrap().status.contains("showtabline: 2"));
    common::completed(&it.host, &mut tui, ":set showtabline&<CR>");
    assert_eq!(ops::bytes(&ctx, option).unwrap(), b"1\n");
    assert!(!tui.frame(80, 23).unwrap().lines[0].starts_with(" 2+ b "));
}

#[test]
fn bufferline_replaces_tabline_in_one_row_and_can_hide_one_listed_buffer() {
    let (it, mut tui) = Windows::with_tui("tabs-buffer-header");
    let plugin = reovim_plugin_bufferline::boot();
    it.host.load("bufferline", plugin.module, plugin.drivers).unwrap();
    tui.tick().unwrap();
    assert!(tui.frame(80, 23).unwrap().lines[0].starts_with("*a"));
    let ctx = it.host.own();
    let option = cell::resolve(
        &ctx,
        ROOT,
        "/self/bufferline/options/always_show_bufferline",
    )
    .unwrap();
    assert_eq!(ops::bytes(&ctx, option).unwrap(), b"true\n");
    ops::put(&ctx, option, b"false".to_vec()).unwrap();
    tui.tick().unwrap();
    assert_eq!(tui.frame(80, 23).unwrap().lines[0].trim_end(), "alpha");
    common::completed(&it.host, &mut tui, ":tabnew b<CR>");
    let frame = tui.frame(80, 23).unwrap();
    assert!(frame.lines[0].starts_with("a  *b"), "{:?}", frame.lines);
    assert!(frame.lines[0].contains("| 1 | 2 "), "{:?}", frame.lines[0]);
    assert_eq!(frame.lines[1].trim_end(), "other");
    assert_eq!(frame.cursor.0, 1);
    let shared =
        cell::resolve(&ctx, ROOT, "/self/dev/display/0/options/showtabline")
            .unwrap();
    ops::put(&ctx, shared, b"0".to_vec()).unwrap();
    tui.tick().unwrap();
    assert_eq!(tui.frame(80, 23).unwrap().lines[0].trim_end(), "other");
    assert_eq!(
        ops::put(&ctx, option, b"invalid".to_vec()),
        Err(Error::Invalid)
    );
    assert_eq!(ops::bytes(&ctx, option).unwrap(), b"false\n");
}

#[test]
fn narrow_default_tabline_matches_captured_name_suffixes() {
    let (it, mut tui) = Windows::with_tui("tabs-narrow-header");
    common::completed(
        &it.host,
        &mut tui,
        ":tabnew one-very-long-name<CR>:1tabclose<CR>",
    );
    for name in ["two", "three", "four", "five"] {
        common::completed(
            &it.host,
            &mut tui,
            &format!(":tabnew {name}-very-long-name<CR>"),
        );
    }
    let row = tui.frame(30, 12).unwrap().lines[0].clone();
    assert_eq!(row, " name  name  name  name  nameX");
}

#[test]
fn tabnew_keeps_its_vim_owner_over_a_container_shaped_scratch_buffer() {
    let (it, mut tui) = Windows::with_tui("tabs-scratch-owner");
    common::completed(&it.host, &mut tui, ":tabnew<CR>ix<Esc>");
    let first = it.api(read_current).unwrap().window;
    let source = it.view(first).over;
    assert_eq!(ops::bytes(&it.host.own(), source).unwrap(), b"x");
    common::completed(&it.host, &mut tui, "<C-w>v");
    let second = it.api(read_current).unwrap().window;
    assert_ne!(second, first);
    assert_eq!(it.view(second).over, source);
}

#[test]
fn prepared_insert_resolver_keeps_early_keys_after_window_and_tab_changes() {
    let (it, mut tui) = Windows::with_tui("tabs-early-resolver");
    it.editor.prepare(&it.host.own());
    common::completed(&it.host, &mut tui, "ia<Esc>");
    assert!(it.editor.resolved_keys() > 0);
    common::completed(&it.host, &mut tui, "<C-w>vix<Esc>");
    let shared = it.view(it.api(read_current).unwrap().window).over;
    assert_eq!(
        ops::bytes(&it.host.own(), shared).unwrap(),
        b"xaalpha\nbeta\ngamma\ndelta\n"
    );
    it.editor.prepare(&it.host.own());
    common::completed(&it.host, &mut tui, ":tabnew<CR>iy<Esc>");
    let source = it.view(it.api(read_current).unwrap().window).over;
    assert_eq!(ops::bytes(&it.host.own(), source).unwrap(), b"y");
    assert_eq!(it.editor.state().mode, reovim_client_api::mode::NORMAL);
}

fn long_file(it: &Windows) {
    let mut lines = String::new();
    for n in 1..=90 {
        writeln!(lines, "origin-{n}").unwrap();
    }
    it.rig.file("long", lines.as_bytes());
}

#[test]
fn a_smaller_passive_pane_keeps_the_top_from_its_last_focused_frame() {
    let (it, mut tui) = Windows::with_tui("window-passive-top");
    long_file(&it);
    common::completed(&it.host, &mut tui, ":e long<CR>80Gzb");
    let before = tui.frame(80, 23).unwrap().lines[0].clone();
    let window = it
        .api(|call| {
            call.split(windows::Split {
                window: it.first,
                ask: empty(),
                axis: 2,
                before: true,
                size: 5,
            })
        })
        .unwrap();
    let smaller = tui.frame(80, 23).unwrap();
    // Five new rows and the separator precede the smaller original.
    assert_ne!(smaller.lines[6].trim_end(), before.trim_end());
    it.api(|call| call.close(window)).unwrap();
    assert_eq!(tui.frame(80, 23).unwrap().lines[0], before);

    common::completed(&it.host, &mut tui, ":split<CR>");
    let split = tui.frame(80, 23).unwrap();
    let new = it.api(read_current).unwrap().window;
    let boundary = usize::try_from(it.rows(new)).unwrap() + 1;
    let passive = split.lines[boundary].trim_end();
    common::completed(&it.host, &mut tui, "<C-w>w");
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    assert_eq!(tui.frame(80, 23).unwrap().lines[boundary].trim_end(), passive);
}

#[test]
fn output_is_unlisted_and_file_navigation_skips_it_in_both_directions() {
    let (it, mut tui) = Windows::with_tui("window-output-unlisted");
    let first = it.view(it.first).over;
    common::completed(&it.host, &mut tui, ":e b<CR>");
    let second = it.view(it.first).over;
    common::completed(&it.host, &mut tui, ":ls<CR>");
    let output = it.api(read_current).unwrap().window;
    let draft = it.view(output).over;
    let ctx = it.host.own();
    assert!(!reovim_client_region::bufferlist::listed(&ctx, draft).unwrap());
    let buffers = common::command(&ctx, "buffers", vec![]);
    let paths: Vec<_> = buffers
        .lines()
        .map(|line| line.split_whitespace().last().unwrap())
        .collect();
    assert_eq!(paths, ["a", "b"]);
    common::completed(&it.host, &mut tui, "<C-w>k:bnext<CR>");
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    assert_eq!(it.view(it.first).over, first);
    common::completed(&it.host, &mut tui, ":bprevious<CR>");
    assert_eq!(it.view(it.first).over, second);
    assert_eq!(it.view(output).over, draft);
}

#[test]
fn only_the_output_window_dismisses_a_shared_readonly_buffer() {
    let (it, mut tui) = Windows::with_tui("window-output-shared");
    common::completed(&it.host, &mut tui, ":ls<CR>");
    let output = it.api(read_current).unwrap().window;
    let draft = it.view(output).over;
    it.focus(it.first);
    let copy = it
        .api(|call| {
            call.split(windows::Split {
                window: it.first,
                ask: open::Ask {
                    target: draft,
                    plugin: "vim".into(),
                    ..empty()
                },
                axis: 1,
                before: false,
                size: 0,
            })
        })
        .unwrap();
    assert_eq!(it.view(copy).over, draft);
    for key in ["<Esc>", "q", "<Esc>"] {
        common::completed(&it.host, &mut tui, key);
        assert_eq!(it.api(read_current).unwrap().window, copy);
    }
    it.focus(output);
    common::completed(&it.host, &mut tui, "q");
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    assert_eq!(it.view(copy).over, draft);
    it.api(|call| call.close(copy)).unwrap();
    assert!(ops::info(&it.host.own(), draft).is_err());
}

#[test]
fn output_replaces_the_previous_listing_from_the_file_or_listing() {
    let (it, mut tui) = Windows::with_tui("window-output-replace");
    common::completed(&it.host, &mut tui, ":e b<CR>:ls<CR>");
    let mut previous = it.api(read_current).unwrap().window;
    for command in ["<C-w>k:buffers<CR>", ":ls<CR>"] {
        common::completed(&it.host, &mut tui, command);
        tui.frame(80, 23).unwrap();
        let next = it.api(read_current).unwrap().window;
        assert_ne!(next, it.first);
        assert!(ops::info(&it.host.own(), previous).is_err());
        previous = next;
    }
    assert_eq!(it.editor.text().lines().collect::<Vec<_>>(), ["a", "b", "dir"]);
    common::completed(&it.host, &mut tui, "<Esc>");
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    assert_eq!(it.editor.text(), "other\n");
}

#[test]
fn a_listing_whose_origin_closed_keeps_its_tab() {
    let (it, mut tui) = Windows::with_tui("window-output-gone");
    common::completed(&it.host, &mut tui, ":tabnew b<CR>:vsplit<CR>");
    let origin = it.api(read_current).unwrap().window;
    common::completed(&it.host, &mut tui, ":ls<CR>");
    let old = it.api(read_current).unwrap();
    it.api(|call| call.close(origin)).unwrap();
    common::completed(&it.host, &mut tui, ":ls<CR>");
    let current = it.api(read_current).unwrap();
    assert_eq!((current.tab, current.window), (old.tab, old.window));
    assert_eq!(
        it.editor.message(),
        "The window that opened this listing has closed"
    );
}

#[test]
fn output_windows_in_other_tabs_survive_replacement() {
    let (it, mut tui) = Windows::with_tui("window-output-tabs");
    common::completed(&it.host, &mut tui, ":ls<CR>");
    let old = it.api(read_current).unwrap().window;
    let draft = it.view(old).over;
    common::completed(&it.host, &mut tui, ":tabnew a<CR>");
    let file = it.api(read_current).unwrap().window;
    common::completed(&it.host, &mut tui, ":ls<CR>");
    let replaced = it.api(read_current).unwrap().window;
    common::completed(&it.host, &mut tui, ":ls<CR>");
    tui.frame(80, 23).unwrap();
    let next = it.api(read_current).unwrap().window;
    assert_ne!(next, file);
    assert_ne!(next, old);
    assert!(ops::info(&it.host.own(), replaced).is_err());
    assert!(ops::info(&it.host.own(), draft).is_ok());
    common::completed(&it.host, &mut tui, "q:tabprevious<CR>");
    assert_eq!(it.api(read_current).unwrap().window, old);
    assert_eq!(it.view(old).over, draft);
}

#[test]
fn command_output_is_readonly_and_both_keys_restore_the_invoking_view() {
    let (it, mut tui) = Windows::with_tui("window-output-close");
    long_file(&it);
    let origin = it.split();
    common::completed(&it.host, &mut tui, ":e long<CR>80Gll");
    let first_row = tui.frame(80, 23).unwrap().lines[0].clone();
    let before = it.view(origin);
    assert!(before.top > 0 && before.cursor > before.top);
    for key in ["q", "<Esc>"] {
        common::completed(&it.host, &mut tui, ":ls /module/fs/root");
        tui.frame(80, 23).unwrap();
        common::completed(&it.host, &mut tui, "<CR>");
        tui.frame(80, 23).unwrap();
        let output = it.api(read_current).unwrap().window;
        assert_ne!(output, origin);
        let name = ":ls /module/fs/root";
        let status = tui.frame(80, 23).unwrap().status;
        assert!(status.starts_with(name), "{status}");
        assert_eq!(it.rows(output), 4);
        let draft = it.view(output).over;
        let ctx = it.host.own();
        let source: Rd = decode(
            &ops::bytes(&ctx, ops::lookup(&ctx, draft, "source").unwrap())
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            it.editor.text().lines().collect::<Vec<_>>(),
            ["a", "b", "dir", "long"]
        );
        common::completed(&it.host, &mut tui, "x");
        assert!(it.editor.message().starts_with("E21:"));
        assert_eq!(
            it.editor.text().lines().collect::<Vec<_>>(),
            ["a", "b", "dir", "long"]
        );
        common::completed(&it.host, &mut tui, key);
        assert_eq!(it.api(read_current).unwrap().window, origin);
        assert_eq!(tui.frame(80, 23).unwrap().lines[0], first_row);
        let after = it.view(origin);
        assert_eq!(
            (after.over, after.cursor, after.top),
            (before.over, before.cursor, before.top)
        );
        assert!(ops::info(&ctx, draft).is_err());
        assert!(ops::info(&ctx, source).is_err());
    }
}

#[test]
fn output_height_is_capped_and_the_last_line_remains_scrollable() {
    let (it, mut tui) = Windows::with_tui("window-output-size");
    let mut text = String::new();
    for n in 1..=80 {
        writeln!(text, "line-{n}").unwrap();
    }
    it.rig.file("many", text.as_bytes());
    let cap = 23 / 3;
    common::completed(&it.host, &mut tui, ":cat many<CR>");
    let frame = tui.frame(80, 23).unwrap();
    let output = it.api(read_current).unwrap().window;
    assert_eq!(it.rows(output) + 1, cap);
    assert_eq!(
        it.editor.text().lines().collect::<Vec<_>>(),
        text.lines().collect::<Vec<_>>()
    );
    assert!(frame.lines.iter().any(|row| row.starts_with("line-1 ")));
    common::completed(&it.host, &mut tui, "G");
    let frame = tui.frame(80, 23).unwrap();
    assert!(frame.lines.iter().any(|row| row.starts_with("line-80")));
    common::completed(&it.host, &mut tui, ":cat many<CR>");
    tui.frame(80, 23).unwrap();
    let replacement = it.api(read_current).unwrap().window;
    assert_ne!(output, replacement);
    assert!(ops::info(&it.host.own(), output).is_err());
    assert_eq!(it.rows(replacement) + 1, cap);
}

#[test]
fn a_multiline_source_error_keeps_both_diagnostics_and_their_severity() {
    let (it, mut tui) = Windows::with_tui("window-output-error");
    it.rig.file("bad", b"missingfirst\nmissingsecond\n");
    common::completed(&it.host, &mut tui, ":source bad<CR>");
    let diagnostics = it.editor.text();
    assert!(
        diagnostics
            .contains("/bad:1:1: E492: Not an editor command: missingfirst")
    );
    assert!(
        diagnostics
            .contains("/bad:2:1: E492: Not an editor command: missingsecond")
    );
    let ctx = it.host.own();
    let stream = cell::resolve(&ctx, ROOT, "/self/vim/messages").unwrap();
    let entries = reovim_client_region::messages::parse(
        &ops::bytes(&ctx, stream).unwrap(),
    )
    .unwrap();
    assert!(
        entries
            .iter()
            .any(|entry| entry.level == 3
                && entry.text == diagnostics.trim_end())
    );
}

#[test]
fn changing_to_a_different_owner_settles_the_original_binding() {
    let (it, mut tui) = Windows::with_tui("binding-other-owner");
    common::completed(&it.host, &mut tui, "<C-w>v:cli!<CR>");
    let cli = it.api(read_current).unwrap().window;
    it.focus(it.first);
    let ctx = it.host.own();
    it.editor.line(&ctx, "bind <Leader>q set nu").unwrap();
    common::completed(&it.host, &mut tui, ":set tm=4294967295<CR><Space>q");
    it.focus(cli);
    assert!(options(&it, it.first).number);
}

#[test]
fn window_command_refused_during_handover_leaves_the_new_window_usable() {
    let (it, mut tui) = Windows::with_tui("binding-window-reentry");
    let original = it.split();
    it.editor.line(&it.host.own(), "bind <Leader>q split").unwrap();
    common::completed(&it.host, &mut tui, ":set tm=4294967295<CR><Space>q");
    it.focus(it.first);
    tui.tick().unwrap();
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    assert!(tui.frame(80, 23).unwrap().status.contains("E36"));
    assert_eq!(it.view(original).cursor, 0);
    common::completed(&it.host, &mut tui, "aX<Esc>");
    assert!(it.editor.text().starts_with("aXlpha"));
}

fn assert_handover_refusal(command: &str, expected: &str) {
    let (it, mut tui) =
        Windows::with_tui(&format!("binding-handover-{command}"));
    it.split();
    let binding = format!("bind <Leader>q {command}");
    it.editor.line(&it.host.own(), &binding).unwrap();
    common::completed(&it.host, &mut tui, ":set tm=4294967295<CR><Space>q");
    it.focus(it.first);
    tui.tick().unwrap();
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    let row = tui.frame(80, 23).unwrap().status;
    assert!(row.contains(expected), "{command}: {row}");
}

#[test]
fn handover_refusal_for_a_window_binding() {
    assert_handover_refusal(
        "close",
        "E565: Not allowed to change text or change window",
    );
}

#[test]
fn handover_refusal_for_a_tab_binding() {
    assert_handover_refusal(
        "tabnew b",
        "E565: Not allowed to change text or change window",
    );
}

#[test]
fn handover_refusal_for_a_buffer_binding() {
    assert_handover_refusal(
        "edit b",
        "E788: Not allowed to edit another buffer now",
    );
}

#[test]
fn leaving_with_quit_all_focuses_the_existing_changed_window() {
    let (it, mut tui) = Windows::with_tui("quit-all-focus");
    common::completed(&it.host, &mut tui, "x:vs b<CR>");
    let second = it.api(read_current).unwrap().window;
    assert_ne!(second, it.first);
    let clean = it.view(second).over;
    common::completed(&it.host, &mut tui, ":qa<CR>");
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    assert_eq!(it.view(second).over, clean);
}
