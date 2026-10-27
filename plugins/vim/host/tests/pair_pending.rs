//! Pending optional pairing must not hold a queued command.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use reovim_client::dev::{Clip, Table};
use reovim_client_api::pairs::{self, PairDecision, PairKey};
use reovim_client_tui::Tui;
use reovim_kernel_interface::{
    Calls, Driver, DriverId, Error, Flags, Hash, Module, Rd, Reply, Rights,
};
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, frame, opened, typed};

struct Busy {
    wait: Cell<bool>,
    key: RefCell<Option<PairKey>>,
    polls: Cell<usize>,
    stale: Cell<bool>,
    suffix: RefCell<String>,
    step: Cell<bool>,
    invalid: Cell<bool>,
    rewind: Cell<bool>,
}

const fn unchanged() -> PairDecision {
    PairDecision {
        generation: 0,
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
        key: PairKey,
    ) -> Result<PairDecision, Error> {
        let mut reply = unchanged();
        reply.generation = key.generation;
        if self.step.get() && key.scalar == u64::from('x') {
            reply.handled = true;
            reply.cursor = key.cursor + 1;
        }
        Ok(reply)
    }

    fn accepted(
        &self,
        _: &dyn Calls,
        _: Rd,
        key: PairKey,
    ) -> Result<bool, Error> {
        let mut stored = self.key.borrow_mut();
        let mut next = stored.take().unwrap_or_else(|| key.clone());
        next.cursor = key.cursor;
        next.generation = key.generation;
        *stored = Some(next);
        Ok(true)
    }

    fn poll(&self, _: &dyn Calls, _: Rd, _: Rd) -> Result<PairDecision, Error> {
        self.polls.set(self.polls.get() + 1);
        if self.wait.get() {
            return Err(Error::Busy);
        }
        let key = self.key.borrow().clone().ok_or(Error::Invalid)?;
        Ok(PairDecision {
            generation: key.generation + u64::from(self.stale.get()),
            handled: key.scalar == u64::from('('),
            edit: key.scalar == u64::from('('),
            at: key.cursor + u64::from(self.invalid.get()) * 1024,
            text: self.suffix.borrow().clone(),
            cursor: if self.rewind.get() { 0 } else { key.cursor },
            ..unchanged()
        })
    }

    fn clear(&self, _: &dyn Calls, _: Rd, _: Rd) -> Result<(), Error> {
        self.key.borrow_mut().take();
        Ok(())
    }
}

fn setup(
    name: &str,
) -> (Rig, Rc<reovim_client::Host>, Tui, Rc<Editor>, Rc<Busy>) {
    let rig = Rig::new(name);
    rig.file("note", b"");
    let host = rig.utilities();
    let provider = Rc::new(Busy {
        wait: Cell::new(true),
        key: RefCell::default(),
        polls: Cell::new(0),
        stale: Cell::new(false),
        suffix: RefCell::new(")".into()),
        step: Cell::new(false),
        invalid: Cell::new(false),
        rewind: Cell::new(false),
    });
    host.load("pairs", provider.clone(), vec![provider.clone()]).unwrap();
    let vim = Editor::new();
    let editor = vim.clone();
    let table: Table = Box::new(move |_| Some(("vim".into(), editor.booted())));
    let mut tui =
        opened(&host, table, Clip::none(), "", Some("note"), None).unwrap();
    frame(&mut tui);
    (rig, host, tui, vim, provider)
}

#[test]
fn a_queued_command_cancels_busy_pairing_and_runs_in_the_same_frame() {
    for (scalar, command, expected) in
        [("x", "<BS>", ""), ("(", "<BS>", ""), ("(", "<Left>", "(")]
    {
        let (_rig, _host, mut tui, vim, provider) =
            setup("pair-pending-command");
        typed(&mut tui, &format!("i{scalar}"));
        frame(&mut tui);
        assert_eq!(vim.text(), scalar);
        assert!(vim.waiting());
        typed(&mut tui, command);
        frame(&mut tui);
        assert_eq!(vim.text(), expected);
        assert_eq!(vim.position(), (0, 0));
        assert!(!vim.waiting());
        provider.wait.set(false);
        tui.tick().unwrap();
        frame(&mut tui);
        assert_eq!(vim.text(), expected, "cancelled work must not return");
    }
}

#[test]
fn scalars_dispatch_before_a_pending_pair_and_the_late_suffix_joins_undo() {
    let (_rig, host, mut tui, vim, provider) = setup("pair-pending-scalar");
    typed(&mut tui, "i(");
    frame(&mut tui);
    assert!(vim.waiting());
    let polls = provider.polls.get();
    let run = format!("a{}", "é".repeat(300));
    typed(&mut tui, &run);
    frame(&mut tui);
    assert_eq!(vim.text(), format!("({run}"));
    assert_eq!(provider.polls.get(), polls, "queued scalars do no exact work");
    provider.wait.set(false);
    vim.poll_pairs(&host.own()).unwrap();
    tui.tick().unwrap();
    frame(&mut tui);
    assert_eq!(vim.text(), format!("({run})"));
    assert!(!vim.waiting());
    typed(&mut tui, "<Esc>u");
    assert_eq!(vim.text(), "");
    typed(&mut tui, "<C-r>");
    assert_eq!(vim.text(), format!("({run})"));
}

#[test]
fn a_stale_late_decision_cannot_edit_accepted_scalars() {
    let (_rig, host, mut tui, vim, provider) = setup("pair-pending-stale");
    typed(&mut tui, "i(ab");
    assert_eq!(vim.text(), "(ab");
    provider.wait.set(false);
    provider.stale.set(true);
    vim.poll_pairs(&host.own()).unwrap();
    frame(&mut tui);
    assert_eq!(vim.text(), "(ab");
    assert!(!vim.waiting());
}

fn full_insertion(tui: &mut Tui, provider: &Busy) -> String {
    provider.wait.set(false);
    *provider.suffix.borrow_mut() = "x".repeat(65_535);
    typed(tui, "i");
    for _ in 0..16 {
        typed(tui, "(");
    }
    format!("{}{}", "(".repeat(16), "x".repeat(16 * 65_535))
}

#[test]
fn refusing_an_oversized_late_suffix_preserves_accepted_text_and_undo() {
    let (_rig, host, mut tui, vim, provider) = setup("pair-pending-full");
    let accepted = full_insertion(&mut tui, &provider);
    provider.step.set(true);
    provider.wait.set(true);
    typed(&mut tui, "x");
    assert!(vim.waiting());
    *provider.suffix.borrow_mut() = ")".into();
    provider.wait.set(false);
    vim.poll_pairs(&host.own()).unwrap();
    assert!(vim.text() == accepted, "refusal preserves accepted text");
    assert!(!vim.waiting());
    typed(&mut tui, "<Esc>u");
    assert_eq!(vim.text(), "");
}

#[test]
fn unloading_a_busy_provider_cancels_without_losing_accepted_text() {
    let (_rig, host, mut tui, vim, _provider) = setup("pair-pending-unload");
    typed(&mut tui, "i(ab");
    host.unload("pairs").unwrap();
    vim.poll_pairs(&host.own()).unwrap();
    frame(&mut tui);
    assert_eq!(vim.text(), "(ab");
    assert!(!vim.waiting());
}

#[test]
fn an_invalid_late_span_preserves_text_and_allows_further_input() {
    let (_rig, host, mut tui, vim, provider) = setup("pair-pending-span");
    typed(&mut tui, "i(ab");
    provider.invalid.set(true);
    provider.wait.set(false);
    vim.poll_pairs(&host.own()).unwrap();
    assert_eq!(vim.text(), "(ab");
    assert!(!vim.waiting());
    provider.wait.set(true);
    typed(&mut tui, "c");
    assert_eq!(vim.text(), "(abc");
}

#[test]
fn a_late_decision_cannot_rewind_the_accepted_insertion_cursor() {
    let (_rig, host, mut tui, vim, provider) = setup("pair-pending-cursor");
    typed(&mut tui, "i(ab");
    provider.rewind.set(true);
    provider.wait.set(false);
    vim.poll_pairs(&host.own()).unwrap();
    assert_eq!(vim.text(), "(ab");
    provider.wait.set(true);
    typed(&mut tui, "c");
    assert_eq!(vim.text(), "(abc");
}

#[test]
fn a_full_compacted_chunk_does_not_reject_the_next_scalar() {
    let (_rig, host, mut tui, vim, provider) = setup("pair-pending-chunk");
    let full = full_insertion(&mut tui, &provider);
    assert!(vim.text() == full, "the insertion fills the named limit");
    provider.wait.set(true);
    *provider.suffix.borrow_mut() = ")".into();
    typed(&mut tui, "a");
    let accepted = format!("{}a{}", "(".repeat(16), "x".repeat(16 * 65_535));
    assert!(vim.text() == accepted, "the next scalar remains visible");
    provider.wait.set(false);
    vim.poll_pairs(&host.own()).unwrap();
    let closed = format!("{}a){}", "(".repeat(16), "x".repeat(16 * 65_535));
    assert!(vim.text() == closed, "the late suffix joins the new chunk");
    typed(&mut tui, "<Esc>u");
    assert_eq!(vim.text(), "");
}
