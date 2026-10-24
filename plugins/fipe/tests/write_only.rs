//! Script resources retain the rights the resource actually grants.

use std::cell::Cell;
use std::rc::Rc;

use reovim_client_api::draft;
use reovim_kernel_interface::{
    Calls, Driver, DriverId, Error, Flags, Hash, Module, Rd, Reply, Rights,
};
use reovim_rig::{Rig, bins};
use reovim_text_api::history;

#[derive(Default)]
struct WriteOnly {
    synced: Cell<bool>,
}

impl Module for WriteOnly {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let rd = ctx.register(DriverId(0), home, Some("cell"))?;
        ctx.report(rd, Flags::WRITE, &[draft::decl(), history::decl()])
    }
}

impl Driver for WriteOnly {
    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }

    fn call(
        &self,
        _: &dyn Calls,
        _: u64,
        api: Hash,
        method: u16,
        _: &[u8],
    ) -> Reply<Vec<u8>> {
        assert_eq!(api, draft::hash());
        assert_eq!(method, 0);
        self.synced.set(true);
        Reply::ok(Vec::new())
    }
}

#[test]
fn write_only_resources_run_write_methods_and_refuse_read_methods() {
    let rig = Rig::new("fipe-write-only");
    let host = rig.scripted();
    let service = Rc::new(WriteOnly::default());
    host.load("write_only", service.clone(), vec![service.clone()]).unwrap();
    let ctx = host.own();
    let write = bins::line(
        &ctx,
        "/self/term",
        concat!(
            "use client.draft\n",
            "draft.sync (draft.at /self/write_only/cell)"
        ),
    )
    .unwrap();
    assert_eq!(write.tier, 0, "{write:?}");
    assert!(service.synced.get());
    service.synced.set(false);
    let read = bins::line(
        &ctx,
        "/self/term",
        concat!(
            "use text.history\n",
            "history.tree (history.at /self/write_only/cell)"
        ),
    )
    .unwrap();
    assert!(read.diagnostics.is_empty(), "{read:?}");
    assert_eq!(read.tier, 2);
    assert!(read.fault.contains("Denied"), "{read:?}");
    assert!(!service.synced.get());
}
