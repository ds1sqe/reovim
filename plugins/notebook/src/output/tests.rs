use alloc::vec::Vec;

use reovim_sdk::sgr;

use super::rows;

#[test]
fn output_rows_sanitize_controls_split_lines_and_bound_unicode() {
    let mut lines = Vec::new();
    rows(&mut lines, 7, "one\r\n\t한\x1b[31m\n", sgr::RED);
    assert_eq!(lines[0].text, "one");
    assert_eq!(lines[1].text, "\t한\u{fffd}[31m");
    assert_eq!(lines[1].at, 7);
    assert_eq!(lines[1].style, sgr::RED);
    rows(&mut lines, 7, &"한".repeat(2000), sgr::GREEN);
    assert_eq!(lines[2].text, "한".repeat(1365));
}

#[test]
fn output_row_protocol_limit_has_an_explicit_clipping_row() {
    let mut lines = Vec::new();
    rows(&mut lines, 4, &"value\n".repeat(4097), sgr::GREEN);
    assert_eq!(lines.len(), 4096, "looks.lines wire bound");
    assert_eq!(lines[0].text, "value");
    assert_eq!(lines.last().unwrap().text, "[output clipped]");
}

use alloc::collections::BTreeSet;

use core::cell::{Cell, RefCell};

use reovim_client::SELF;
use reovim_client::dev::{self, Clip};
use reovim_client_api::{buffers, looks, notebook};
use reovim_kernel_interface::{
    Calls, Decl, DriverId, Error, Flags, Handle, Kind, Op, Out, Outcome, Rd,
    Reply, Rights, Token,
};
use reovim_rig::Rig;
use reovim_sdk::{cell, ops, walk::ROOT};

use crate::Notebook;

struct Count<'a> {
    inner: &'a dyn Calls,
    draft: Rd,
    handles: RefCell<BTreeSet<Handle>>,
    reads: Cell<usize>,
    starts: Cell<usize>,
}

impl Calls for Count<'_> {
    fn register(
        &self,
        driver: DriverId,
        parent: Rd,
        name: Option<&str>,
    ) -> Result<Rd, Error> {
        self.inner.register(driver, parent, name)
    }

    fn name(&self, rd: Rd, name: Option<&str>) -> Result<(), Error> {
        self.inner.name(rd, name)
    }

    fn report(&self, rd: Rd, flags: Flags, apis: &[Decl]) -> Result<(), Error> {
        self.inner.report(rd, flags, apis)
    }

    fn unregister(&self, rd: Rd) -> Result<(), Error> {
        self.inner.unregister(rd)
    }

    fn changed(&self, rd: Rd, kind: Kind) -> Result<(), Error> {
        self.inner.changed(rd, kind)
    }

    fn done(&self, token: Token, outcome: Outcome) -> Result<(), Error> {
        self.inner.done(token, outcome)
    }

    fn open(&self, rd: Rd, rights: Rights) -> Result<Handle, Error> {
        let h = self.inner.open(rd, rights)?;
        if rd == self.draft {
            self.handles.borrow_mut().insert(h);
        }
        Ok(h)
    }

    fn submit(&self, op: Op) -> Reply<Out> {
        if matches!(&op, Op::Read { h, .. }
            if self.handles.borrow().contains(h))
        {
            self.reads.set(self.reads.get() + 1);
        }
        if matches!(&op, Op::Read { h, at: 0, .. }
            if self.handles.borrow().contains(h))
        {
            self.starts.set(self.starts.get() + 1);
        }
        self.inner.submit(op)
    }
}

#[test]
fn unchanged_frames_share_one_read_and_an_edit_refreshes_once() {
    let rig = Rig::new("notebook-cached-source");
    let host = rig.utilities();
    dev::boot(
        &host,
        alloc::boxed::Box::new(|_| None),
        Clip::none(),
        "",
        None,
        None,
        "",
    )
    .unwrap();
    let own = host.own();
    let mut ctx: &dyn Calls = &own;
    let list = cell::resolve(ctx, ROOT, "/self/dev/buffers").unwrap();
    let h = ctx.open(list, Rights::WRITE).unwrap();
    let draft = buffers::Call(&mut ctx, h).scratch().unwrap();
    let dh = ctx.open(draft, Rights::READ.union(Rights::WRITE)).unwrap();
    reovim_text_api::text::Call(&mut ctx, dh)
        .replace(reovim_text_api::text::Edit {
            at: 0,
            len: 0,
            text: "42\n".into(),
        })
        .unwrap();
    let loaded = Notebook::default();
    let name = ops::info(ctx, draft).unwrap().name.unwrap();
    let node = loaded.came(ctx, SELF, &name).unwrap();
    notebook::Api::run(&loaded, ctx, node, 0).unwrap();
    let rd = ops::lookup(ctx, node, "looks").unwrap();
    let counted = Count {
        inner: ctx,
        draft,
        handles: RefCell::default(),
        reads: Cell::new(0),
        starts: Cell::new(0),
    };
    let range =
        looks::Range { window: reovim_client_api::NONE, from: 0, to: 3 };
    looks::Api::lines(&loaded, &counted, rd, range).unwrap();
    let before = counted.reads.get();
    for _ in 0..20 {
        let range =
            looks::Range { window: reovim_client_api::NONE, from: 0, to: 3 };
        let lines =
            looks::Api::lines(&loaded, &counted, rd, range.clone()).unwrap();
        assert_eq!(lines[0].text, "42");
        assert_eq!(lines[0].style, sgr::GREEN);
        assert_eq!(
            looks::Api::runs(&loaded, &counted, rd, range).unwrap().items,
            []
        );
    }
    assert_eq!(counted.starts.get(), 1, "one initial source split");
    assert_eq!(counted.reads.get(), before, "unchanged frames never read");
    notebook::Api::run(&loaded, &counted, node, 0).unwrap();
    let after_run = counted.reads.get();
    let range =
        looks::Range { window: reovim_client_api::NONE, from: 0, to: 3 };
    looks::Api::lines(&loaded, &counted, rd, range.clone()).unwrap();
    looks::Api::runs(&loaded, &counted, rd, range).unwrap();
    assert_eq!(
        counted.reads.get(),
        after_run,
        "a rerun preserves the cached split at the same generation"
    );
    reovim_text_api::text::Call(&mut ctx, dh)
        .replace(reovim_text_api::text::Edit {
            at: 0,
            len: 2,
            text: "21".into(),
        })
        .unwrap();
    let range =
        looks::Range { window: reovim_client_api::NONE, from: 0, to: 3 };
    looks::Api::lines(&loaded, &counted, rd, range).unwrap();
    let after = counted.reads.get();
    assert!(after > before, "the edit refreshed the snapshot");
    for _ in 0..20 {
        let range =
            looks::Range { window: reovim_client_api::NONE, from: 0, to: 3 };
        let lines =
            looks::Api::lines(&loaded, &counted, rd, range.clone()).unwrap();
        assert_eq!(lines[0].style, sgr::DIM);
        assert_eq!(
            looks::Api::runs(&loaded, &counted, rd, range).unwrap().items,
            []
        );
    }
    assert_eq!(counted.starts.get(), 3, "one edit caused one new split");
    assert_eq!(counted.reads.get(), after, "unchanged frames never reread");
    ops::shut(ctx, &[h, dh]);
}
