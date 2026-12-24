//! Admit file presentations between input turns. A hidden draft keeps its
//! installed signs until a shown file needs the slot.
use alloc::{collections::BTreeSet, format, string::String, vec::Vec};
use reovim_client_api::{
    NONE,
    windows::{tabs, windows},
};
use reovim_kernel_interface::{Calls, Error, Flags, Rd, Rights};
use reovim_sdk::{cell, decode, ops, walk::ROOT};

use crate::{Binding, Git, Visibility, schedule};

const PRESENTATIONS: usize = 8;

impl Git {
    pub(super) fn discover(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let shown = shown(ctx)?;
        let order = self.next_show();
        let mut waiting = self.waiting.borrow_mut();
        for (_, (binding, _)) in
            waiting.extract_if(.., |draft, _| !shown.contains(draft))
        {
            let _ = ctx.unregister(binding.node);
        }
        drop(waiting);
        for entry in self.served.borrow_mut().iter_mut() {
            entry.visibility(ctx, shown.contains(&entry.draft), order);
        }
        for draft in shown.iter().copied().filter(|draft| {
            !self.served.borrow().iter().any(|s| s.draft == *draft)
        }) {
            self.discover_one(ctx, &shown, draft)?;
        }
        Ok(())
    }

    fn discover_one(
        &self,
        ctx: &dyn Calls,
        shown: &BTreeSet<Rd>,
        draft: Rd,
    ) -> Result<(), Error> {
        let name = ops::info(ctx, draft)?.name.ok_or(Error::Invalid)?;
        let candidate = self
            .binding(ctx, draft, &name)
            .and_then(|binding| Ok((binding, file(ctx, draft)?)));
        let (binding, source) = match candidate {
            Ok(candidate) => candidate,
            Err(Error::Unsupported | Error::Invalid | Error::Gone) => {
                return Ok(());
            }
            Err(error) => return Err(error),
        };
        let Err(error) = self.try_admit(ctx, binding, &source, shown) else {
            return Ok(());
        };
        let prior = self
            .waiting
            .borrow_mut()
            .get_mut(&draft)
            .and_then(|(_, prior)| prior.replace(error));
        // Tried again on a later turn; a silent server is not told of.
        if prior == Some(error) || error == Error::Busy {
            return Ok(());
        }
        let name = source.1;
        if error == Error::NoSpace {
            return self.no_space(ctx, &name);
        }
        self.messages.push(ctx, 4, &format!("discover Git {name}: {error:?}"))
    }

    pub(super) fn request(
        &self,
        ctx: &dyn Calls,
        binding: Binding,
    ) -> Result<(), Error> {
        self.try_admit(ctx, binding, &file(ctx, binding.draft)?, &shown(ctx)?)?
            .then_some(())
            .ok_or(Error::NoSpace)
    }

    /// False means all presentation slots are pinned. A refusal from a
    /// downstream provider retains its own error, including `NoSpace`.
    fn try_admit(
        &self,
        ctx: &dyn Calls,
        binding: Binding,
        (directory, name): &(Rd, String),
        shown: &BTreeSet<Rd>,
    ) -> Result<bool, Error> {
        if !self.make_room(ctx, shown) {
            return Ok(false);
        }
        self.admit(ctx, binding, *directory, name.as_bytes())?;
        Ok(true)
    }

    pub(super) fn next_show(&self) -> u64 {
        let order = self.show_order.get().saturating_add(1);
        self.show_order.set(order);
        order
    }

    fn make_room(&self, ctx: &dyn Calls, shown: &BTreeSet<Rd>) -> bool {
        let held = self.served.borrow();
        if held.len() < PRESENTATIONS {
            return true;
        }
        let oldest = held
            .iter()
            .enumerate()
            .filter(|(_, s)| !shown.contains(&s.draft) && !s.busy())
            .min_by_key(|(_, s)| s.shown)
            .map(|(at, _)| at);
        drop(held);
        let Some(at) = oldest else { return false };
        let mut entry = self.served.borrow_mut().remove(at);
        schedule::retire(ctx, &mut entry);
        true
    }
}

impl crate::Served {
    pub(super) const fn busy(&self) -> bool {
        self.action.is_some() || self.preview.is_some() || self.blame.is_some()
    }

    fn visibility(&mut self, ctx: &dyn Calls, visible: bool, order: u64) {
        if !visible {
            self.visibility = Visibility::Hidden;
            schedule::close_query(ctx, self.query.take());
            return;
        }
        self.shown = order;
        if self.visibility != Visibility::Hidden {
            return;
        }
        self.visibility = Visibility::Returning;
        if self.installed.as_ref().is_none_or(|cached| {
            schedule::buffer_head(ctx, self.buffer) != Ok(cached.revision)
        }) {
            self.due = 0;
        }
    }
}

fn file(ctx: &dyn Calls, draft: Rd) -> Result<(Rd, String), Error> {
    let rd = ops::lookup(ctx, draft, "source")?;
    let source: Rd = decode(&ops::bytes(ctx, rd)?)?;
    if ops::info(ctx, source)?.flags.contains(Flags::CONTAINER) {
        return Err(Error::Unsupported);
    }
    let path = ops::where_is(ctx, source)?;
    if !path.starts_with("/module/fs/root/") {
        return Err(Error::Unsupported);
    }
    let (parent, name) = path.rsplit_once('/').ok_or(Error::Unsupported)?;
    Ok((cell::resolve(ctx, ROOT, parent)?, name.into()))
}

fn shown(ctx: &dyn Calls) -> Result<BTreeSet<Rd>, Error> {
    let manager = cell::resolve(ctx, ROOT, "/self/dev/windows")?;
    let windows = ops::children(ctx, manager)?;
    let handle = ctx.open(manager, Rights::READ)?;
    let result = shown_in(ctx, windows, handle);
    ops::close(ctx, handle)?;
    result
}

fn shown_in(
    ctx: &dyn Calls,
    windows: Vec<Rd>,
    handle: reovim_kernel_interface::Handle,
) -> Result<BTreeSet<Rd>, Error> {
    let mut caller = ctx;
    let mut call = windows::Call(&mut caller, handle);
    let current = call.current()?;
    let tab: tabs::Tab = decode(&ops::bytes(ctx, current.tab)?)?;
    let mut shown = BTreeSet::new();
    for window in windows {
        let pane = call.inspect(window)?;
        if pane.tab == current.tab
            && pane.over != NONE
            && pane.place.is_empty()
            && (tab.zoomed == NONE || tab.zoomed == window || pane.floating)
        {
            shown.insert(pane.over);
        }
    }
    Ok(shown)
}
