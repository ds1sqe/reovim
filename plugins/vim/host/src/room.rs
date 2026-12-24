//! Room for the next file: hidden files that are saved make way for it.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;
use reovim_kernel_interface::{Calls, Error, Rd, Rights};
use reovim_sdk::{cell, ops, walk::ROOT};
use reovim_text_api::leaving::{self, Ask, Left};

use crate::{Editor, Listed, drafted, logged, saves::Writing};

/// A text below this gives little room, and goes after all larger ones.
const SMALL: u64 = 1 << 20;

/// The most files [`Ask`] takes.
const MOST: usize = 1024;

/// What this Client knows of its files when room is short.
#[derive(Default)]
pub struct Room {
    /// The hidden drafts, the longest unseen first.
    hidden: RefCell<Vec<Rd>>,
    /// What helps where a file has to stay, for the log.
    help: RefCell<Option<String>>,
}

impl Editor {
    /// `draft` left a window: of the hidden ones it is now the last seen.
    pub(super) fn unseen(&self, draft: Rd) {
        self.seen(draft);
        self.room.hidden.borrow_mut().push(draft);
    }

    /// `draft` is in a window again, or closed.
    pub(super) fn seen(&self, draft: Rd) {
        self.room.hidden.borrow_mut().retain(|rd| *rd != draft);
    }

    /// Say what helps where a file had no room: after the line that says
    /// there was none, so the row keeps this one. Whether there was
    /// something to say.
    pub(super) fn say_help(&self, ctx: &dyn Calls) -> Result<bool, Error> {
        let Some(help) = self.room.help.take() else { return Ok(false) };
        logged(ctx, 3, &help).map(|()| true)
    }

    /// Why the text of `source` stays, and the way to it. The text Module
    /// still has it, also when the file is gone.
    fn help(&self, ctx: &dyn Calls, source: Rd) -> Result<String, Error> {
        let name = self.where_source(ctx, true, Some(source), None)?;
        let name = name.unwrap_or_default();
        let ask = Ask { source, held: Vec::new() };
        Ok(match leaving(ctx, ask) {
            Ok(_) => {
                format!("no room: {name} changed outside, :e {name} first")
            }
            Err(Error::Gone) => format!(
                "no room: {name} is gone from the disk, :e {name} and :w first"
            ),
            Err(Error::NoSpace) => {
                format!("{name} has grown past 64 MiB, its old text is kept")
            }
            Err(_) => format!(
                "no room: {name} cannot be read, :e {name} has its text"
            ),
        })
    }

    /// The draft over `source`, with room for its text.
    pub(super) fn roomed(
        &self,
        ctx: &dyn Calls,
        source: Rd,
    ) -> Result<Rd, Error> {
        self.with_room(ctx, source, || drafted(ctx, Some(source)))
    }

    /// What `act` makes of `source`, which it opens or reads again. Where
    /// that has no room, the hidden files that take it are closed, as
    /// `:bd` does, and the log says so. All stay when they are too few.
    pub(super) fn with_room<T>(
        &self,
        ctx: &dyn Calls,
        source: Rd,
        act: impl Fn() -> Result<T, Error>,
    ) -> Result<T, Error> {
        let first = act();
        if !matches!(first, Err(Error::NoSpace)) {
            return first;
        }
        let mut going = self.going(ctx)?;
        going.truncate(MOST);
        let held = going.iter().map(|item| item.source).collect();
        let none = |stays| Left { going: Vec::new(), stays };
        let left = match leaving(ctx, Ask { source, held }) {
            Ok(left) => left,
            // No room helps a file past the largest text.
            Err(Error::NoSpace) => none(source),
            Err(_) => none(Rd::NONE),
        };
        if left.stays != Rd::NONE {
            *self.room.help.borrow_mut() = Some(self.help(ctx, left.stays)?);
        }
        if left.going.is_empty() {
            return first;
        }
        going.retain(|item| left.going.contains(&item.source));
        for item in going {
            let path = self.draft_path(ctx, item.draft, Some(item.source))?;
            self.retire_source(ctx, item.draft)?;
            let path = path.unwrap_or_default();
            logged(ctx, 4, &format!("closed {path} to make room"))?;
        }
        act()
    }

    /// The files that can go, the longest unseen first.
    fn going(&self, ctx: &dyn Calls) -> Result<Vec<Listed>, Error> {
        let mut going = self.listed(ctx)?;
        going.retain(|item| self.may_go(ctx, item).unwrap_or(false));
        let hidden = self.room.hidden.borrow();
        going.sort_by_cached_key(|item| {
            let small = !holds(ctx, item.draft, SMALL).unwrap_or(false);
            (small, hidden.iter().position(|rd| *rd == item.draft))
        });
        Ok(going)
    }

    /// Whether closing this file loses only its undo and marks: it is
    /// saved, in no window, not under a mounted view and no write is on
    /// its way. That its file still has the text is for [`leaving`].
    fn may_go(&self, ctx: &dyn Calls, item: &Listed) -> Result<bool, Error> {
        let draft = item.draft;
        let writing = self.writing.borrow();
        let writing = writing.as_ref().and_then(Writing::draft);
        if writing == Some(draft)
            || self.view_of(draft).is_some()
            || self.unsaved_draft(ctx, draft)?
        {
            return Ok(false);
        }
        let window = self.windows_call(ctx, |call| {
            crate::window_commands::displayed_window(ctx, call, draft)
        })?;
        Ok(window.is_none())
    }
}

/// The first of `ask.held` that make room for `ask.source`. An older
/// Server knows no answer: nothing can leave then.
fn leaving(mut ctx: &dyn Calls, ask: Ask) -> Result<Left, Error> {
    let opener = cell::resolve(ctx, ROOT, "/module/text/open")?;
    let h = ctx.open(opener, Rights::WRITE)?;
    let leaving = leaving::Call(&mut ctx, h).leaving(ask);
    ops::close(ctx, h)?;
    leaving
}

/// Whether `rd` has more than `least` bytes.
fn holds(ctx: &dyn Calls, rd: Rd, least: u64) -> Result<bool, Error> {
    let h = ctx.open(rd, Rights::READ)?;
    let read = ops::read(ctx, h, least, 1);
    ops::close(ctx, h)?;
    Ok(!read?.is_empty())
}
