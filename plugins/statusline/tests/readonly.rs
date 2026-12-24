//! A plain READ Resource through Client drafts, Vim, layout and status.

use reovim_client::dev::{self, Clip, Table};
use reovim_client_api::{chrome::rows, draft};
use reovim_client_tui::Tui;
use reovim_kernel_interface::{
    Booted, Calls, Driver, DriverId, Error, Flags, Module, Rd, Reply, Rights,
    part,
};
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, typed};
use reovim_sdk::{cell, ops, walk::ROOT};
use reovim_text_api::{history, publish, text};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

struct ReadOnly {
    rd: Cell<Rd>,
    bytes: RefCell<Vec<u8>>,
}

impl Module for ReadOnly {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let rd = ctx.register(DriverId(0), home, Some("text"))?;
        self.rd.set(rd);
        ctx.report(rd, Flags::READ, &[])
    }
}

impl Driver for ReadOnly {
    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }

    fn read(
        &self,
        _: &dyn Calls,
        _: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        Reply::ok(part(&self.bytes.borrow(), at, len))
    }
}

/// Each is refused.
const EDITS: [&str; 11] = [
    "x",
    "i",
    "o",
    "R",
    "cw",
    "J",
    "u",
    "<C-r>",
    ":w<CR>",
    ":s/a/Z/<CR>",
    ":delete<CR>",
];

#[test]
fn readonly_has_no_history_refuses_mutations_and_fences_rows_by_generation() {
    let rig = Rig::new("readonly-presentation");
    rig.file("other", b"ordinary\n");
    let source =
        Rc::new(ReadOnly { rd: Cell::new(Rd(0)), bytes: RefCell::default() });
    source
        .bytes
        .replace(format!("{}\nsecond\n", "abcdefghij".repeat(12)).into_bytes());
    rig.load(
        "readonly",
        Booted { module: source.clone(), drivers: vec![source.clone()] },
    )
    .unwrap();
    let host = rig.utilities();
    let editor = Editor::new();
    let plugin = editor.clone();
    let table: Table = Box::new(move |_| Some(("vim".into(), plugin.booted())));
    let dev =
        dev::boot(&host, table, Clip::none(), "", None, None, "").unwrap();
    let minibuffer = reovim_plugin_minibuffer::boot();
    host.load("minibuffer", minibuffer.module, minibuffer.drivers).unwrap();
    let bufferline = reovim_plugin_bufferline::boot();
    host.load("bufferline", bufferline.module, bufferline.drivers).unwrap();
    let statusline = reovim_plugin_statusline::boot();
    host.load("statusline", statusline.module, statusline.drivers).unwrap();
    let mut tui = Tui::open(host.clone(), dev).unwrap();
    tui.frame(80, 24).unwrap();
    typed(&mut tui, &format!(":e rd:{}<CR>", source.rd.get().0));
    let shown = tui.frame(80, 24).unwrap();
    assert!(shown.status.contains("[readonly]"), "{}", shown.status);
    assert!(!shown.status.contains("r0"));
    let over = tui.over().unwrap();
    let own = host.own();
    let mut ctx = &own as &dyn Calls;
    assert!(!ops::info(ctx, over).unwrap().apis.contains(&history::hash()));
    let h = ctx.open(over, Rights::READ | Rights::WRITE).unwrap();
    let before = ops::whole(ctx, h).unwrap();
    assert_eq!(
        text::Call(&mut ctx, h).replace(text::Edit {
            at: 0,
            len: 1,
            text: "X".into(),
        }),
        Err(Error::Denied)
    );
    assert_eq!(publish::Call(&mut ctx, h).save(), Err(Error::Denied));
    assert_eq!(ops::write(ctx, h, 0, b"X".to_vec()), Err(Error::Denied));
    for key in EDITS {
        typed(&mut tui, key);
        tui.frame(80, 24).unwrap();
        assert_eq!(
            editor.message(),
            "E21: Cannot make changes, 'modifiable' is off"
        );
        assert_eq!(ops::whole(ctx, h).unwrap(), before);
        assert_eq!(editor.text().as_bytes(), before);
    }
    typed(&mut tui, ":set wrap<CR>");
    tui.frame(80, 24).unwrap();
    let rows = cell::resolve(ctx, ROOT, "/self/dev/windows/0/layout").unwrap();
    let layout = ctx.open(rows, Rights::READ).unwrap();
    let generation = draft::Call(&mut ctx, h).generation().unwrap();
    let query = rows::Move {
        over,
        head: generation,
        at: 0,
        delta: 1,
        want: Vec::new(),
    };
    let moved = rows::Call(&mut ctx, layout).advance(query.clone()).unwrap();
    assert!(moved.cursor > 0 && moved.cursor < 120);
    source.bytes.replace(b"changed\nsecond\n".to_vec());
    draft::Call(&mut ctx, h).reload().unwrap();
    let after = draft::Call(&mut ctx, h).generation().unwrap();
    assert!(after > generation);
    assert_eq!(
        rows::Call(&mut ctx, layout).advance(query.clone()),
        Err(Error::Stale)
    );
    let fresh = rows::Move { head: after, ..query.clone() };
    assert_eq!(
        rows::Call(&mut ctx, layout).advance(fresh.clone()),
        Err(Error::Stale)
    );
    tui.tick().unwrap();
    tui.frame(80, 24).unwrap();
    assert_eq!(rows::Call(&mut ctx, layout).advance(query), Err(Error::Stale));
    let moved = rows::Call(&mut ctx, layout).advance(fresh).unwrap();
    assert_eq!(moved.cursor, 8);
    ops::close(ctx, layout).unwrap();
    ops::close(ctx, h).unwrap();
    typed(&mut tui, ":e other<CR>");
    tui.frame(80, 24).unwrap();
    assert_eq!(editor.text(), "ordinary\n", "readonly is never unsaved");
    typed(&mut tui, ":wall<CR>");
    tui.frame(80, 24).unwrap();
    assert!(!editor.message().contains("E21"));
}
