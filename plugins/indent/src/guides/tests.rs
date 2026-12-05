use super::*;

use alloc::rc::Rc;
use core::cell::Cell;
use reovim_kernel_interface::{
    Driver, DriverId, Flags, Hash, Module, Rd, Reply,
};
use reovim_sdk::{cell, encode, walk::ROOT};

#[test]
fn whitespace_depth_uses_tab_stops_and_preserves_actual_indent() {
    assert_eq!(indentation(" \t  value\n", 4), (6, false));
    assert_eq!(indentation(" \t  value\n", 8), (10, false));
    assert_eq!(indentation("\t \n", 4), (5, true));
    assert_eq!(indentation("\n", 8), (0, true));
    let mut items = Vec::new();
    append(&mut items, 7, 6, 2).unwrap();
    assert_eq!(
        items.iter().map(|v| v.column).collect::<Vec<_>>(),
        alloc::vec![0, 2, 4]
    );
    assert!(items.iter().all(|v| v.at == 7
        && v.text == "│"
        && v.placement == looks::Virtual::OVERLAY));
}

#[test]
fn named_depth_and_output_bounds_refuse_without_partial_append() {
    let mut items = Vec::new();
    assert_eq!(append(&mut items, 0, 66, 2), Err(Error::NoSpace));
    assert_eq!(items, Vec::new());
    for at in 0..8 {
        append(&mut items, at, 64, 2).unwrap();
    }
    let before = items.clone();
    assert_eq!(append(&mut items, 9, 2, 2), Err(Error::NoSpace));
    assert_eq!(items, before);
}

struct EditingDraft(Cell<u64>);

impl Module for EditingDraft {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let draft = ctx.register(DriverId(0), home, Some("draft"))?;
        ctx.report(
            draft,
            Flags::READ.union(Flags::CONTAINER),
            &[draft::decl()],
        )?;
        let child = ctx.register(DriverId(0), draft, Some("syntax"))?;
        ctx.report(child, Flags::READ, &[view::decl()])
    }
}

impl Driver for EditingDraft {
    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }

    fn call(
        &self,
        _: &dyn Calls,
        _: u64,
        api: Hash,
        _: u16,
        _: &[u8],
    ) -> Reply<Vec<u8>> {
        if api == draft::hash() {
            return Reply::ok(encode(&self.0.get()));
        }
        assert_eq!(api, view::hash());
        let answer = view::Indent { generation: self.0.get(), columns: 4 };
        self.0.set(answer.generation + 1);
        Reply::ok(encode(&answer))
    }
}

#[test]
fn indent_advice_refuses_an_edit_during_the_read() {
    let rig = reovim_rig::Rig::new("indent-edit-during-read");
    let host = rig.utilities();
    let draft = Rc::new(EditingDraft(Cell::new(1)));
    host.load("editing", draft.clone(), alloc::vec![draft]).unwrap();
    let own = host.own();
    let facts = Facts {
        over: cell::resolve(&own, ROOT, "/self/editing/draft").unwrap(),
        generation: 1,
        cursor: 0,
        line: 0,
        focused: true,
        indentguides: true,
        tabstop: 8,
        shiftwidth: 2,
        top: 0,
        segments: Vec::new(),
    };
    assert_eq!(advice(&own, &facts, 0, 2), Err(Error::Stale));
}
