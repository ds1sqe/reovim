//! Directory reply bounds through the real explorer and Vim host.

use super::{Windows, common, read_current};
use reovim_client_api::{directory, window};
use reovim_kernel_interface::{
    Calls, Driver, DriverId, Error, Flags, Module, ModuleId, Rd, Reply, Rights,
};
use reovim_sdk::{cell, ops, walk::ROOT};
use std::{cell::Cell, rc::Rc};

#[derive(Default)]
struct Mixed {
    watches: Cell<usize>,
    watched_at_enumeration: Cell<bool>,
}

impl Module for Mixed {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let dir = ctx.register(DriverId(0), home, Some("mixed"))?;
        ctx.report(dir, Flags::READ.union(Flags::CONTAINER), &[])?;
        // The parent is blue. Plain cells separate the 4,096 green runs.
        let apis = [window::decl()];
        let alternating = [&apis[..], &[]];
        for i in 0..8192 {
            let name = format!("f{i:04}");
            let rd = ctx.register(DriverId(0), dir, Some(&name))?;
            ctx.report(rd, Flags::READ, alternating[i % 2])?;
        }
        Ok(())
    }
}

impl Driver for Mixed {
    fn lookup(&self, _: &dyn Calls, _: Rd, name: &str) -> Reply<Rd> {
        if name.is_empty() {
            self.watched_at_enumeration.set(self.watches.get() > 0);
        }
        Reply::err(Error::Unsupported)
    }

    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }

    fn watch(&self, _: &dyn Calls, _: Rd, on: bool) -> Reply<()> {
        let held = self.watches.get();
        self.watches.set(if on { held + 1 } else { held - 1 });
        Reply::ok(())
    }
}

fn mixed(it: &Windows) -> (Rc<Mixed>, ModuleId, Rd) {
    let module = Rc::new(Mixed::default());
    let id =
        it.host.load("styles", module.clone(), vec![module.clone()]).unwrap();
    let dir =
        cell::resolve(&it.host.own(), ROOT, "/self/styles/mixed").unwrap();
    (module, id, dir)
}

#[test]
fn edit_refuses_excess_styles_and_keeps_the_file() {
    let (it, mut tui) = Windows::with_tui("directory-refusal");
    let (module, _, dir) = mixed(&it);
    let ctx = it.host.own();
    let home = cell::resolve(&ctx, ROOT, "/self/directories").unwrap();
    let before = ops::children(&ctx, home).unwrap();
    let file = it.view(it.first).over;
    common::completed(&it.host, &mut tui, &format!(":e rd:{}<CR>", dir.0));
    let frame = tui.frame(80, 23).unwrap();
    assert!(frame.status.trim_end().ends_with("list directory mixed: Invalid"));
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    assert_eq!(it.view(it.first).over, file);
    assert!(frame.lines.iter().any(|line| line.starts_with("alpha")));
    assert_eq!(ops::children(&ctx, home).unwrap(), before);
    assert!(module.watched_at_enumeration.get());
    assert_eq!(module.watches.get(), 0);

    it.rig.file("dir/note", b"a small listing\n");
    common::completed(&it.host, &mut tui, ":e dir<CR>");
    let frame = tui.frame(80, 23).unwrap();
    assert!(frame.lines.iter().any(|line| line.starts_with("note")));
    common::completed(&it.host, &mut tui, "G<CR>");
    assert_eq!(it.editor.text(), "a small listing\n");
}

#[test]
fn refused_startup_listing_leaves_an_editable_empty_window() {
    let it = Windows::starting_at(
        "startup-list-refused",
        false,
        super::Editor::new(),
        None,
    );
    let (_, _, directory) = mixed(&it);
    let ctx = it.host.own();
    let service = cell::resolve(&ctx, ROOT, "/self/directories/list").unwrap();
    it.editor.directory_provider(service, Some(directory));
    let dev = ops::parent(&ctx, it.manager).unwrap();
    let mut tui = reovim_client_tui::Tui::open(it.host.clone(), dev).unwrap();
    let frame = tui.frame(80, 23).unwrap();
    assert!(frame.status.contains("list directory mixed: Invalid"));
    assert_eq!(it.editor.text(), "");
    common::completed(&it.host, &mut tui, "iworking<Esc>");
    assert_eq!(it.editor.text(), "working");
}

#[test]
fn refused_relist_preserves_the_previous_source_and_entry() {
    let it = Windows::new("directory-relist");
    let (module, id, directory) = mixed(&it);
    let ctx = it.host.own();
    let service = cell::resolve(&ctx, ROOT, "/self/directories/list").unwrap();
    let h = ctx.open(service, Rights::READ.union(Rights::WRITE)).unwrap();
    let mut calls: &dyn Calls = &ctx;
    let mut api = directory::Call(&mut calls, h);
    it.rig.file("dir/note", b"");
    let source = api.list(it.source("dir")).unwrap().source;
    let result = api.relist(directory::Relist { source, directory });
    assert_eq!(result.unwrap_err(), Error::Invalid);
    let row = directory::Row { source, row: 1 };
    assert_eq!(api.entry(row).unwrap(), it.source("dir/note"));
    assert_eq!(ops::bytes(&ctx, source).unwrap(), b"../\nnote\n");
    assert_eq!(module.watches.get(), 0);
    // Joining two green runs brings the snapshot exactly to the limit.
    let separator = ops::lookup(&ctx, directory, "f0001").unwrap();
    it.host.calls(id).unregister(separator).unwrap();
    let listed = api.relist(directory::Relist { source, directory }).unwrap();
    assert_eq!(listed.source, source);
    let names =
        window::Span { from: 4, to: 15, style: reovim_client_api::GREEN };
    assert_eq!(listed.spans[1], names);
    assert_eq!(module.watches.get(), 1);
    api.release(source).unwrap();
    assert_eq!(module.watches.get(), 0);
    ops::close(&ctx, h).unwrap();
}
