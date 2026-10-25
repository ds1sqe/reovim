//! Window context ownership through the public Client manager.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use reovim_client::{Host, dev};
use reovim_client_api::windows::{geometry, window_owner, windows};
use reovim_client_api::{NONE, open, window};
use reovim_kernel_interface::{
    Calls, Driver, DriverId, Error, Flags, Hash, Module, ModuleId, Rd, Reply,
    Rights,
};
use reovim_plugin_vim::notation::keys;
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, SaveSource, Seen, Stub};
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
        _: geometry::Split,
    ) -> Result<(), Error> {
        Ok(())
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
    manager: Rd,
    first: Rd,
    fitting: Rc<Fitting>,
}

impl Windows {
    fn new(name: &str) -> Self {
        let rig = Rig::new(name);
        rig.file("a", b"alpha\nbeta\ngamma\ndelta\n");
        rig.file("b", b"other\n");
        std::fs::create_dir(rig.dir().join("dir")).unwrap();
        let host = rig.utilities();
        let editor = Editor::new();
        let seen = Seen::default();
        let table: dev::Table = Box::new(move |want| match want {
            dev::Want::Named("cli") => Some((
                "cli".into(),
                Stub::typing(&seen, "$ ", Box::new(|_, _, _| Ok(()))),
            )),
            _ => Some(("vim".into(), editor.booted())),
        });
        let root =
            dev::boot(&host, table, dev::Clip::none(), "", Some("a"), None, "")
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
            manager,
            first,
            fitting: fitting.clone(),
        };
        it.api(|call| call.geometry(fitting.rd.get())).unwrap();
        it.view(first);
        it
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

    fn split(&self) -> Rd {
        self.api(|call| {
            call.split(windows::Split {
                window: NONE,
                ask: empty(),
                axis: 1,
                before: false,
            })
        })
        .unwrap()
    }

    fn view(&self, window: Rd) -> window::View {
        let ctx = self.host.own();
        let rd = cell::resolve(&ctx, window, "view").unwrap();
        decode(&ops::bytes(&ctx, rd).unwrap()).unwrap()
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
    assert_eq!(it.api(|call| call.close(second)), Err(Error::Busy));
    assert_eq!(it.api(read_current).unwrap(), before);
    source.complete(Ok(()));
    it.view(second);
    it.focus(it.first);
    assert_eq!(source.bytes(), b"xbefore\n");
    assert_eq!(it.view(it.first).over, it.view(second).over);
}
