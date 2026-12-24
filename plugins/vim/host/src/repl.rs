//! A disposable transcript edited by Vim, executing on an existing surface.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::ops::Range;

use reovim_client_api::{looks, notebook};
use reovim_client_sh::{Act, Line};
use reovim_kernel_interface::{Calls, Error, Flags, Handle, Rd, Rights};
use reovim_sdk::{cell, decode, encode, ops, sgr, walk::ROOT};

use crate::reload::Place;
use crate::{
    DRIVER, Edit, Editor, Input, Key, Mode, NONE, buffers, count, drafted,
};

mod origin;
mod output;

const PROMPT: &str = "fipe> ";
const WRITE: &str = "REPL: no source target; transcript writes are refused";

// Ordinary open cookies name registered non-root rds; zero is our owner.
const OWNER: u64 = 0;

pub struct Repl {
    draft: Rd,
    binding: Binding,
    name: String,
    opening: bool,
    looks: Option<Rd>,
    owner_handle: Option<Handle>,
    ending: bool,
    entry: usize,
    spans: Vec<Span>,
    history: Line,
    edited: bool,
}

#[derive(Clone)]
struct Binding {
    path: String,
    rd: Rd,
    shared: bool,
    name: String,
}

struct Span {
    range: Range<usize>,
    style: u64,
    diagnostic: bool,
}

#[derive(Clone, Copy)]
pub enum Action {
    Submit,
    Recall(Key),
}

impl Repl {
    fn new(draft: Rd, binding: Binding, name: String) -> Self {
        Self {
            draft,
            binding,
            name,
            opening: true,
            looks: None,
            owner_handle: None,
            ending: false,
            entry: PROMPT.len(),
            spans: alloc::vec![Span {
                range: 0..PROMPT.len(),
                style: sgr::DIM,
                diagnostic: false,
            }],
            history: Line::default(),
            edited: false,
        }
    }

    fn range(&self, text: &str) -> Range<usize> {
        let end = text.len() - usize::from(text.ends_with('\n'));
        self.entry.min(end)..end
    }

    fn moved(&mut self, edit: &Edit) {
        self.edited |=
            count(edit.at).saturating_add(count(edit.len)) >= self.entry;
        self.entry = carried(self.entry, edit, false);
        self.spans.retain_mut(|span| moved_span(span, edit));
    }
}

fn carried(point: usize, edit: &Edit, right: bool) -> usize {
    let (at, len) = (count(edit.at), count(edit.len));
    if point < at || point == at && !right {
        point
    } else if point >= at.saturating_add(len) {
        point - len + edit.text.len()
    } else {
        at
    }
}

fn moved_span(span: &mut Span, edit: &Edit) -> bool {
    let at = count(edit.at);
    let end = at.saturating_add(count(edit.len));
    if span.diagnostic && at <= span.range.end && end >= span.range.start {
        return false;
    }
    span.range = carried(span.range.start, edit, true)
        ..carried(span.range.end, edit, false);
    span.range.start < span.range.end
}

impl Editor {
    pub(super) fn is_repl(&self) -> bool {
        let buffer = self.vim.borrow().buffer();
        self.repl.borrow().as_ref().is_some_and(|it| Some(it.draft) == buffer)
    }

    pub(super) fn repl_buffer(&self, draft: Rd) -> bool {
        self.repl.borrow().as_ref().is_some_and(|it| it.draft == draft)
    }

    pub(super) fn repl_writable(&self) -> bool {
        if !self.is_repl() {
            return true;
        }
        self.fails(WRITE);
        false
    }

    pub(super) fn repl_command(
        &self,
        ctx: &dyn Calls,
    ) -> Result<Result<String, String>, Error> {
        if self.is_repl() {
            return Ok(Ok(String::new()));
        }
        let binding = self.repl_binding(ctx)?;
        if binding.is_none()
            && self.vim.borrow().source().is_none()
            && self.unsaved(ctx)?
        {
            self.fails(crate::E37);
            return Ok(Err(crate::E37.into()));
        }
        self.sent_or_kept(ctx, Place::Other)?;
        let retained = binding.is_some();
        let repl = prepared(ctx, binding)?;
        let name = repl.name.clone();
        self.repl.replace(Some(repl));
        match self.shown(ctx, NONE, "vim", retained, &name, "") {
            Ok(true) => Ok(Ok(String::new())),
            Ok(false) => {
                self.repl_dispose(ctx)?;
                Ok(Err(self.message()))
            }
            Err(error) => {
                self.repl_dispose(ctx)?;
                Err(error)
            }
        }
    }

    fn repl_binding(&self, ctx: &dyn Calls) -> Result<Option<Binding>, Error> {
        let draft = self.vim.borrow().buffer().ok_or(Error::Closed)?;
        let source = self.vim.borrow().source();
        let fipe = source
            .map(|rd| ops::info(ctx, rd))
            .transpose()?
            .and_then(|info| info.name)
            .is_some_and(|name| {
                name.rsplit_once('.')
                    .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("fipe"))
            });
        if !fipe && !has_runs(ctx, draft)? {
            return Ok(None);
        }
        Ok(Some(Binding {
            path: ops::where_is(ctx, draft)?,
            rd: draft,
            shared: true,
            name: self.stay()?.name.clone().unwrap_or_default(),
        }))
    }

    pub(super) fn repl_draft(&self, name: &str) -> Option<Rd> {
        self.repl
            .borrow()
            .as_ref()
            .filter(|it| it.opening && it.name == name)
            .map(|it| it.draft)
    }

    pub(super) fn repl_started(
        &self,
        ctx: &dyn Calls,
        home: Rd,
    ) -> Result<(), Error> {
        if !self.is_repl() {
            return Ok(());
        }
        let draft = self.vim.borrow().buffer().ok_or(Error::Closed)?;
        let number = ops::info(ctx, draft)?.name.ok_or(Error::Invalid)?;
        let parent = ctx.register(DRIVER, home, Some(&number))?;
        ctx.report(parent, Flags::CONTAINER, &[])?;
        let looks = ctx.register(DRIVER, parent, Some("looks"))?;
        ctx.report(looks, Flags::READ, &[looks::decl()])?;
        self.repl.borrow_mut().as_mut().ok_or(Error::Closed)?.looks =
            Some(looks);
        let owner = ops::lookup(ctx, draft, "owner")?;
        ops::put(ctx, owner, crate::encode(&looks))?;
        // This handle lives until module unload; its close owns disposal.
        let owner_handle = ctx.open(looks, Rights::READ)?;
        let mut held = self.repl.borrow_mut();
        let repl = held.as_mut().ok_or(Error::Closed)?;
        repl.opening = false;
        repl.owner_handle = Some(owner_handle);
        let _ = self.vim.borrow_mut().insert_at(repl.entry);
        Ok(())
    }

    pub(super) fn repl_opened(&self, rd: Rd) -> u64 {
        let held = self.repl.borrow();
        let Some(repl) = held.as_ref() else { return rd.0 };
        if repl.looks == Some(rd) && repl.owner_handle.is_none() {
            return OWNER;
        }
        rd.0
    }

    pub(super) fn repl_closed(
        &self,
        ctx: &dyn Calls,
        cookie: u64,
    ) -> Result<(), Error> {
        if cookie != OWNER {
            return Ok(());
        }
        if let Some(repl) = self.repl.borrow_mut().as_mut() {
            repl.owner_handle = None;
        }
        self.repl_dispose(ctx)
    }

    pub(super) fn repl_dispose(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let Some(repl) = self.repl.take() else { return Ok(()) };
        let mut vim = self.vim.borrow_mut();
        if vim.buffer() == Some(repl.draft) {
            vim.leave();
        }
        vim.forgot(repl.draft, None);
        drop(vim);
        let closed = close_draft(ctx, repl.draft);
        let looks = repl
            .looks
            .map(|looks| ctx.unregister(ops::parent(ctx, looks)?))
            .transpose();
        let owner = repl.owner_handle.map(|h| ops::close(ctx, h)).transpose();
        let looks = looks.map(drop);
        let owner = owner.map(drop);
        closed.and(looks).and(owner).inspect_err(|error| {
            let _ = crate::logged(
                ctx,
                4,
                &format!("REPL: closing transcript: {error:?}"),
            );
        })
    }

    pub(super) fn repl_ending(&self) {
        let buffer = self.vim.borrow().buffer();
        if let Some(repl) = self
            .repl
            .borrow_mut()
            .as_mut()
            .filter(|it| Some(it.draft) == buffer)
        {
            repl.ending = true;
        }
    }

    pub(super) fn repl_unshown(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let draft = self.repl.borrow().as_ref().map(|repl| repl.draft);
        let Some(draft) = draft else { return Ok(()) };
        if self.stays.borrow().values().any(|stay| stay.draft == draft) {
            return Ok(());
        }
        self.repl_dispose(ctx)
    }

    pub(super) fn repl_finished(&self, ctx: &dyn Calls) -> Result<(), Error> {
        if self.repl.borrow().as_ref().is_some_and(|it| it.ending) {
            self.repl_dispose(ctx)?;
        }
        Ok(())
    }

    pub(super) fn repl_resumed(&self, ctx: &dyn Calls) -> Result<(), Error> {
        if !self.stay()?.asked.get() || self.repl.borrow().is_none() {
            return Ok(());
        }
        let opening = self.repl.borrow().as_ref().is_some_and(|it| it.opening);
        if opening {
            self.repl_dispose(ctx)?;
        }
        self.stay()?.asked.set(false);
        self.stay()?.leaving.set(false);
        self.returning.set(None);
        self.fails("REPL: region switch was refused");
        Ok(())
    }

    pub(super) fn repl_moved(&self, edit: &Edit) {
        let buffer = self.vim.borrow().buffer();
        if let Some(repl) = self
            .repl
            .borrow_mut()
            .as_mut()
            .filter(|it| Some(it.draft) == buffer)
        {
            repl.moved(edit);
        }
    }

    pub(super) fn repl_key(
        &self,
        ctx: &dyn Calls,
        input: &Input,
    ) -> Result<Option<Action>, Error> {
        let Some(key) = Key::of(input.press.key) else { return Ok(None) };
        if !matches!(key, Key::Enter | Key::Up | Key::Down) || !self.is_repl() {
            return Ok(None);
        }
        let rows = self.sized(ctx)?;
        let mut vim = self.vim.borrow_mut();
        if !matches!(vim.mode(), Mode::Normal | Mode::Insert)
            || !vim.showcmd().is_empty()
        {
            return Ok(None);
        }
        let at = count(vim.view(rows).cursor);
        let held = self.repl.borrow();
        let range = held.as_ref().ok_or(Error::Closed)?.range(vim.text());
        if !range.contains(&at) && at != range.end {
            return Ok(None);
        }
        let action = match key {
            Key::Enter if vim.mode() == Mode::Insert && at == range.end => {
                Some(Action::Submit)
            }
            Key::Up if !vim.text()[range.start..at].contains('\n') => {
                Some(Action::Recall(key))
            }
            Key::Down if !vim.text()[at..range.end].contains('\n') => {
                Some(Action::Recall(key))
            }
            _ => None,
        };
        Ok(action)
    }

    pub(super) fn repl_acted(
        &self,
        ctx: &dyn Calls,
        action: Action,
    ) -> Result<(), Error> {
        match action {
            Action::Submit => self.repl_submit(ctx),
            Action::Recall(key) => self.repl_recall(ctx, key),
        }
    }

    fn repl_recall(&self, ctx: &dyn Calls, key: Key) -> Result<(), Error> {
        let vim = self.vim.borrow();
        let mode = vim.mode();
        let mut held = self.repl.borrow_mut();
        let repl = held.as_mut().ok_or(Error::Closed)?;
        let range = repl.range(vim.text());
        if repl.edited {
            repl.history.put(0, &vim.text()[range.clone()]);
            repl.edited = false;
        }
        if repl.history.key(key) != Act::Redraw {
            return Ok(());
        }
        let text = String::from(repl.history.text());
        drop(held);
        drop(vim);
        self.repl_replace(ctx, range, text)?;
        self.repl.borrow_mut().as_mut().ok_or(Error::Closed)?.edited = false;
        self.repl_cursor(mode);
        Ok(())
    }

    fn repl_replace(
        &self,
        ctx: &dyn Calls,
        range: Range<usize>,
        text: String,
    ) -> Result<(), Error> {
        self.sync(ctx)?;
        let mut vim = self.vim.borrow_mut();
        let effect = vim
            .ran(|vim| vim.replace(range.start, range.end - range.start, text));
        drop(vim);
        let crate::Effect::Edits(edits) = effect else {
            return Err(Error::Invalid);
        };
        self.send_each(ctx, &edits)?;
        self.sync(ctx)
    }

    fn repl_cursor(&self, mode: Mode) {
        let mut vim = self.vim.borrow_mut();
        let end = vim.text().len() - usize::from(vim.text().ends_with('\n'));
        if mode == Mode::Insert {
            let _ = vim.insert_at(end);
        } else {
            let line = vim.text().matches('\n').count() + 1;
            let _ = vim.goto(&format!("{line}:{}", usize::MAX));
        }
    }
}

fn prepared(ctx: &dyn Calls, binding: Option<Binding>) -> Result<Repl, Error> {
    let draft = drafted(ctx, None)?;
    prepare_draft(ctx, draft, binding).inspect_err(|_| discard(ctx, draft))
}

fn prepare_draft(
    mut ctx: &dyn Calls,
    draft: Rd,
    binding: Option<Binding>,
) -> Result<Repl, Error> {
    let h = ctx.open(draft, Rights::READ.union(Rights::WRITE))?;
    let edit = crate::text::Edit { at: 0, len: 0, text: PROMPT.into() };
    let result = crate::text::Call(&mut ctx, h)
        .replace(edit)
        .and_then(|()| crate::draft::Call(&mut ctx, h).sync());
    let closed = ops::close(ctx, h);
    result.and(closed)?;
    let number = ops::info(ctx, draft)?.name.ok_or(Error::Invalid)?;
    let name = format!("[Fipe REPL {number}]");
    let binding = binding.unwrap_or(Binding {
        path: ops::where_is(ctx, draft)?,
        rd: draft,
        shared: false,
        name: String::new(),
    });
    Ok(Repl::new(draft, binding, name))
}

fn discard(ctx: &dyn Calls, draft: Rd) {
    if let Err(error) = close_draft(ctx, draft) {
        let _ = crate::logged(ctx, 4, &format!("REPL: cleanup: {error:?}"));
    }
}

fn close_draft(mut ctx: &dyn Calls, draft: Rd) -> Result<(), Error> {
    let root = cell::resolve(ctx, ROOT, "/self/dev/buffers")?;
    let h = ctx.open(root, Rights::WRITE)?;
    let result = buffers::Call(&mut ctx, h).close(draft);
    ops::close(ctx, h)?;
    crate::closed_draft(result)
}

fn has_runs(ctx: &dyn Calls, draft: Rd) -> Result<bool, Error> {
    let number = ops::info(ctx, draft)?.name.ok_or(Error::Invalid)?;
    let node =
        match cell::resolve(ctx, ROOT, &format!("/self/notebook/{number}")) {
            Ok(node) => node,
            Err(Error::Invalid | Error::Gone | Error::Unsupported) => {
                return Ok(false);
            }
            Err(error) => return Err(error),
        };
    let reply: Rd = decode(&ops::call(
        ctx,
        node,
        notebook::hash(),
        &notebook::decl().methods[2],
        encode(&()),
    )?)?;
    let cells: notebook::Cells = decode(&ops::bytes(ctx, reply)?)?;
    Ok(!cells.runs.is_empty())
}

#[cfg(test)]
mod tests;
