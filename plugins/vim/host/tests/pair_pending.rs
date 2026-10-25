//! Pending optional pairing must not hold a queued command.

use std::{cell::Cell, rc::Rc};

use reovim_client::dev::{Clip, Table};
use reovim_client_api::pairs::{self, PairDecision, PairKey};
use reovim_client_tui::Tui;
use reovim_kernel_interface::{
    Calls, Driver, DriverId, Error, Flags, Hash, Module, Rd, Reply, Rights,
};
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, frame, opened, typed};

struct Busy(Cell<bool>);

const fn unchanged() -> PairDecision {
    PairDecision {
        active: true,
        handled: false,
        edit: false,
        at: 0,
        len: 0,
        text: String::new(),
        cursor: 0,
    }
}

impl Module for Busy {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let rd = ctx.register(DriverId(0), home, Some("resolve"))?;
        ctx.report(rd, Flags::READ, &[pairs::decl()])
    }
}

impl Driver for Busy {
    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        h: u64,
        api: Hash,
        method: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        if api != pairs::hash() {
            return Reply::err(Error::Unsupported);
        }
        pairs::dispatch(self, ctx, Rd(h), method, input).into()
    }
}

impl pairs::Api for Busy {
    fn before(
        &self,
        _: &dyn Calls,
        _: Rd,
        _: PairKey,
    ) -> Result<PairDecision, Error> {
        Ok(unchanged())
    }

    fn after(
        &self,
        _: &dyn Calls,
        _: Rd,
        key: PairKey,
    ) -> Result<PairDecision, Error> {
        if self.0.get() {
            return Err(Error::Busy);
        }
        if key.scalar != u64::from('(') {
            return Ok(unchanged());
        }
        Ok(PairDecision {
            handled: true,
            edit: true,
            at: key.cursor,
            text: ")".into(),
            cursor: key.cursor,
            ..unchanged()
        })
    }

    fn clear(&self, _: &dyn Calls, _: Rd, _: Rd) -> Result<(), Error> {
        Ok(())
    }
}

fn setup(name: &str) -> (Rig, Tui, Rc<Editor>, Rc<Busy>) {
    let rig = Rig::new(name);
    rig.file("note", b"");
    let host = rig.utilities();
    let provider = Rc::new(Busy(Cell::new(true)));
    host.load("pairs", provider.clone(), vec![provider.clone()]).unwrap();
    let vim = Editor::new();
    let editor = vim.clone();
    let table: Table = Box::new(move |_| Some(("vim".into(), editor.booted())));
    let mut tui =
        opened(&host, table, Clip::none(), "", Some("note"), None).unwrap();
    frame(&mut tui);
    (rig, tui, vim, provider)
}

#[test]
fn a_queued_command_cancels_busy_pairing_and_runs_in_the_same_frame() {
    for (scalar, command, expected) in
        [("x", "<BS>", ""), ("(", "<BS>", ""), ("(", "<Left>", "(")]
    {
        let (_rig, mut tui, vim, provider) = setup("pair-pending-command");
        typed(&mut tui, &format!("i{scalar}"));
        frame(&mut tui);
        assert_eq!(vim.text(), scalar);
        assert!(vim.waiting());
        typed(&mut tui, command);
        frame(&mut tui);
        assert_eq!(vim.text(), expected);
        assert_eq!(vim.position(), (0, 0));
        assert!(!vim.waiting());
        provider.0.set(false);
        tui.tick().unwrap();
        frame(&mut tui);
        assert_eq!(vim.text(), expected, "cancelled work must not return");
    }
}

#[test]
fn a_scalar_keeps_its_order_behind_a_pending_pair() {
    let (_rig, mut tui, vim, provider) = setup("pair-pending-scalar");
    typed(&mut tui, "i(");
    frame(&mut tui);
    assert!(vim.waiting());
    typed(&mut tui, "a");
    frame(&mut tui);
    assert_eq!(vim.text(), "(");
    provider.0.set(false);
    tui.tick().unwrap();
    frame(&mut tui);
    assert_eq!(vim.text(), "(a)");
    assert_eq!(vim.position(), (0, 2));
    assert!(!vim.waiting());
}
