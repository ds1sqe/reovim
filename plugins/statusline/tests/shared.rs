//! Server events and derived presentation share one frame.

use std::cell::Cell;
use std::rc::Rc;

use reovim_client::dev::{self, Clip, Table};
use reovim_client_tui::Tui;
use reovim_kernel_interface::{
    Booted, Calls, Driver, DriverId, Error, Flags, Kind, Module, Rd, Reply,
    Rights, part,
};
use reovim_rig::{Rig, shown};
use reovim_sdk::{encode, ops};
use reovim_text_api::{open, text};

struct Shared {
    buffer: Rd,
    cursor: Cell<u64>,
    modified: Cell<bool>,
}

impl Module for Shared {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let view = ctx.register(DriverId(0), home, Some("view"))?;
        ctx.report(view, Flags::READ, &[])
    }
}

impl Driver for Shared {
    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }

    fn read(
        &self,
        ctx: &dyn Calls,
        _: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        self.frame(ctx, at, len).into()
    }
}

impl Shared {
    fn frame(
        &self,
        ctx: &dyn Calls,
        at: u64,
        len: usize,
    ) -> Result<Vec<u8>, Error> {
        let (events, cursor) = ops::since(ctx, self.cursor.get())?;
        self.cursor.set(cursor);
        self.modified.set(
            self.modified.get()
                || events.iter().any(|event| {
                    event.rd == self.buffer && event.kind == Kind::Modify
                }),
        );
        Ok(part(&encode(&shown(self.buffer, "")), at, len))
    }
}

#[test]
fn a_second_clients_edit_changes_text_and_revision_in_the_same_frame() {
    let rig = Rig::new("chrome-shared-events");
    rig.file("one", b"before\n");
    let mut other = rig.client();
    let source = other.resolve("/module/fs/root/one").unwrap();
    let opener = other.resolve("/module/text/open").unwrap();
    let h = other.open(opener, Rights::WRITE).unwrap();
    let buffer = open::Call(other.tree(), h).open(source).unwrap();
    other.close(h).unwrap();
    let host = rig.host();
    let shared = Rc::new(Shared {
        buffer,
        cursor: Cell::new(0),
        modified: Cell::new(false),
    });
    let reader = shared.clone();
    let table: Table = Box::new(move |_| {
        Some((
            "shared".into(),
            Booted { module: reader.clone(), drivers: vec![reader.clone()] },
        ))
    });
    let dev = dev::boot(&host, table, Clip::none(), "", Some("one"), None, "")
        .unwrap();
    let plugin = reovim_plugin_statusline::boot();
    host.load("statusline", plugin.module, plugin.drivers).unwrap();
    let mut tui = Tui::open(host, dev).unwrap();
    let before = tui.frame(80, 24).unwrap();
    assert_eq!(before.lines[0], "before");
    assert_eq!(before.status, "one  1:1  r1 All   ");
    assert!(!shared.modified.get(), "no server edit has happened yet");
    let h = other.open(buffer, Rights::WRITE).unwrap();
    text::Call(other.tree(), h)
        .replace(text::Edit { at: 0, len: 6, text: "after".into() })
        .unwrap();
    other.close(h).unwrap();
    tui.tick().unwrap();
    let after = tui.frame(80, 24).unwrap();
    assert!(
        shared.modified.get(),
        "Plugin Since saw the server event this tick"
    );
    assert_eq!(after.lines[0], "after");
    assert_eq!(after.status, "one  1:1  r2[+] All   ");
}
