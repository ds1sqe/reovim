//! `upstream`: what this Client does where another one changed the text
//! under it. `ask` says W12 and leaves the choice to the person. `follow`
//! shows the other text in a window without edits of its own. `keep` puts
//! a refused edit over the other text, which one `u` shows. What a value
//! cannot do safely is asked.

use alloc::{collections::BTreeSet, format, string::String};
use core::cell::Cell;
use reovim_client_api::{draft, keyboard::Press, outside, windows::UPSTREAM};
use reovim_kernel_interface::{Calls, Error, Rd, Rights};
use reovim_sdk::ops;
use reovim_text_api::pages;

use crate::display_options::client_value;
use crate::{
    Editor, Stay,
    peers::{changes, over, shared},
};

/// What `upstream` has done in one window.
#[derive(Default)]
pub struct Seen {
    /// The events up to which `follow` has compared the text.
    cursor: Cell<u64>,
    /// The generation that `keep` has put over the other text: a second
    /// refusal of the same edit is asked.
    kept: Cell<u64>,
    /// The other text came, and no key was typed since.
    told: Cell<bool>,
}

fn chosen(ctx: &dyn Calls, value: &str) -> Result<bool, Error> {
    Ok(client_value(ctx, UPSTREAM)? == value)
}

/// Whether the other text can be taken or replaced in this window. A
/// mounted or paged view can do neither.
fn has_choice(ctx: &dyn Calls, stay: &Stay) -> Result<bool, Error> {
    if stay.mounted.get().is_some() {
        return Ok(false);
    }
    let apis = ops::info(ctx, stay.draft)?.apis;
    Ok(apis.contains(&outside::hash()) && !apis.contains(&pages::hash()))
}

/// Whether the Buffer had an event since the last look at it. An own
/// flush under way has one still to come.
fn moved(mut ctx: &dyn Calls, stay: &Stay) -> Result<bool, Error> {
    if !has_choice(ctx, stay)? {
        return Ok(false);
    }
    let status = draft::Call(&mut ctx, stay.h).status()?;
    if status.pending || status.uncertain {
        return Ok(false);
    }
    let cursor = &stay.upstream.cursor;
    let now = outside::Call(&mut ctx, stay.h).moved(cursor.get())?;
    cursor.set(now.cursor);
    Ok(now.moved)
}

/// Under `keep`, whether an edit of `draft` is asked because another
/// program has changed the file as well.
pub fn disk_moved(mut ctx: &dyn Calls, draft: Rd) -> Result<bool, Error> {
    if !chosen(ctx, "keep")?
        || !ops::info(ctx, draft)?.apis.contains(&outside::hash())
    {
        return Ok(false);
    }
    let h = ctx.open(draft, Rights::READ)?;
    let changed = outside::Call(&mut ctx, h).changed();
    ops::close(ctx, h)?;
    Ok(changed == Ok(true))
}

impl Editor {
    /// Under `follow`, show what other Clients did to the text of each
    /// window, once no command is half typed.
    pub(super) fn follow(&self, ctx: &dyn Calls) -> Result<(), Error> {
        if !chosen(ctx, "follow")? || !self.rests() {
            return Ok(());
        }
        let stays = self.stays.borrow().clone();
        let mut done = BTreeSet::new();
        for stay in stays.values().filter(|stay| done.insert(stay.draft)) {
            self.follow_in(ctx, stay)?;
        }
        Ok(())
    }

    fn follow_in(&self, ctx: &dyn Calls, stay: &Stay) -> Result<(), Error> {
        if moved(ctx, stay)?
            && self.take_theirs(ctx, stay)?
            && !stay.upstream.told.replace(true)
        {
            self.says(&self.shows_theirs(ctx, stay.draft));
        }
        Ok(())
    }

    /// Whether no key waits, and neither a selection, a half-typed command
    /// nor a save is open.
    fn rests(&self) -> bool {
        let vim = self.vim.borrow();
        let open = vim.line_open() || vim.visual_anchor().is_some();
        drop(vim);
        !open
            && self.queue.borrow().is_empty()
            && self.writing.borrow().is_none()
            && self.model_held.borrow().is_none()
            && self.nothing_waits()
    }

    /// A key was typed: the next text from elsewhere is told again.
    pub(super) fn heard(&self, keys: &[Press]) {
        if !keys.is_empty() {
            let stays = self.stays.borrow();
            stays.values().for_each(|stay| stay.upstream.told.set(false));
        }
    }

    fn shows_theirs(&self, ctx: &dyn Calls, draft: Rd) -> String {
        let name = self.file_name(ctx, draft);
        format!("{name} now shows another Client's text")
    }

    /// Take the shared text into a window that has no edit of its own
    /// left to save. Whether another text came.
    fn take_theirs(
        &self,
        mut ctx: &dyn Calls,
        stay: &Stay,
    ) -> Result<bool, Error> {
        let shared = changes(ctx, over(ctx, stay.draft)?)?;
        let seen = outside::Seen { draft: stay.draft, head: stay.told.get().0 };
        let local = outside::Call(&mut ctx, stay.h).known(seen)?;
        let same = shared.head == local.head;
        if same && shared.published == local.published {
            return Ok(false);
        }
        let saved = [local.base, local.published, shared.published];
        if local.edited || !saved.contains(&local.head) {
            return Ok(false);
        }
        let h = ctx.open(stay.draft, Rights::WRITE)?;
        let taken = outside::Call(&mut ctx, h).take(stay.draft);
        ops::close(ctx, h)?;
        taken?;
        // The other windows read a draft again when it has changed.
        if self.stay()?.draft != stay.draft {
            return Ok(!same);
        }
        self.pair_clear(ctx);
        let bytes = ops::whole(ctx, stay.h)?;
        self.vim.borrow_mut().dropped();
        let edit = self.vim.borrow_mut().followed(&bytes);
        if let Some(edit) = &edit {
            self.repl_moved(edit);
        }
        Ok(!same)
    }

    /// Under `follow`, a key that was refused as the text had gone on
    /// ends with that text shown. The key is not run on it: nobody saw it.
    pub(super) fn caught_up(&self, ctx: &dyn Calls) -> Result<bool, Error> {
        let stay = self.stay()?;
        if !chosen(ctx, "follow")?
            || !has_choice(ctx, &stay)?
            || !self.take_theirs(ctx, &stay)?
        {
            return Ok(false);
        }
        stay.upstream.told.set(true);
        self.fails(&self.shows_theirs(ctx, stay.draft));
        Ok(true)
    }

    /// Whether `:wa` writes `draft`: not where all that is unsaved in it
    /// came from another Client that this one follows.
    pub(super) fn is_for_all(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
    ) -> Result<bool, Error> {
        if chosen(ctx, "follow")? {
            return self.unsaved_here(ctx, draft);
        }
        self.unsaved_draft(ctx, draft)
    }

    /// `draft` stands at the edit `head`, back at the text that `keep` had
    /// gone over: a save writes over nothing unseen now.
    pub(super) fn theirs_shown(&self, draft: Rd, head: u64) {
        let left = &mut *self.unwritten.borrow_mut();
        for edits in [&mut left.kept, &mut left.over.edits] {
            edits.retain(|at, theirs| *at != draft || *theirs < head);
        }
    }

    /// Under `keep`, put a refused edit over the text that refused it, for
    /// the next flush to send. Once for an edit, and never where another
    /// program changed the file too: its text is in no history.
    pub(super) fn keeps_mine(
        &self,
        mut ctx: &dyn Calls,
    ) -> Result<bool, Error> {
        let stay = self.stay()?;
        if !chosen(ctx, "keep")? || !has_choice(ctx, &stay)? {
            return Ok(false);
        }
        let generation = draft::Call(&mut ctx, stay.h).generation()?;
        // Asked first: an edit that comes later has another head.
        let Ok(theirs) = shared(ctx, stay.draft) else { return Ok(false) };
        let mut file = outside::Call(&mut ctx, stay.h);
        let seen = outside::Seen { draft: stay.draft, head: 0 };
        let over = outside::Over { head: theirs.head, fix_eol: false };
        if stay.upstream.kept.get() == generation
            || !file.known(seen)?.edited
            || file.changed() != Ok(false)
            || file.overwrite(over) != Ok(true)
        {
            return Ok(false);
        }
        stay.upstream.kept.set(generation);
        self.unwritten.borrow_mut().kept.insert(stay.draft, theirs.head);
        self.vim.borrow_mut().dropped();
        let name = self.file_name(ctx, stay.draft);
        self.says(&format!(
            "{name} keeps mine over another Client's text; u shows theirs"
        ));
        self.publish_message(ctx)?;
        Ok(true)
    }
}
