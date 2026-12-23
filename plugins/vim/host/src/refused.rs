//! A change the Server has no room for: the text stays on the screen,
//! unsaved, and what would lose it is refused with that reason.

use alloc::{format, string::String};

use super::{Calls, E37, Editor, Error, Handle, NEWEST, Rd, Rights, ops};
use reovim_client_api::draft;

pub const KEPT: &str = "E: history full: change kept here, not stored";
pub const NOT_WRITTEN: &str = "E: not written: history full";

/// Whether the draft `h` holds text the Server refused.
fn held(mut ctx: &dyn Calls, h: Handle) -> Result<bool, Error> {
    let status = draft::Call(&mut ctx, h).status()?;
    Ok(!status.pending && status.error == "no space")
}

pub fn holds(ctx: &dyn Calls, rd: Rd) -> Result<bool, Error> {
    if !ops::info(ctx, rd)?.apis.contains(&draft::hash()) {
        return Ok(false);
    }
    let h = ctx.open(rd, Rights::READ)?;
    let result = held(ctx, h);
    ops::close(ctx, h)?;
    result
}

/// Drop refused text before a forced reload or quit, which discards only
/// what the Server has.
pub fn forget(mut ctx: &dyn Calls, h: Handle) -> Result<bool, Error> {
    let held = held(ctx, h)?;
    if held {
        draft::Call(&mut ctx, h).reload()?;
    }
    Ok(held)
}

/// [`forget`] for the draft a window shows, a mounted view included.
pub fn forget_shown(ctx: &dyn Calls, shown: Rd) -> Result<(), Error> {
    if !holds(ctx, shown)? {
        return Ok(());
    }
    let h = ctx.open(shown, Rights::READ | Rights::WRITE)?;
    let result = forget(ctx, h);
    ops::close(ctx, h)?;
    result.map(|_| ())
}

impl Editor {
    /// The Server had no room for a flush. Say it once for each change.
    /// The next change, a write and `u` ask the Server again; a frame
    /// alone does not.
    pub(super) fn keep_refused(
        &self,
        mut ctx: &dyn Calls,
        (rd, h): (Rd, Handle),
        generation: u64,
    ) -> Result<(), Error> {
        if held(ctx, h)? {
            self.kept.set(Some((rd, generation)));
            self.edits_taken(false);
            let mut vim = self.vim.borrow_mut();
            vim.unstored();
            vim.warn(KEPT);
            return Ok(());
        }
        let pending = draft::Call(&mut ctx, h).status()?.pending;
        if pending { Ok(()) } else { Err(Error::NoSpace) }
    }

    /// The text without an edit that cannot be: the draft's, where it
    /// holds what the Server has no room for, or else the Server's.
    pub(super) fn edit_taken_back(&self, ctx: &dyn Calls) -> Result<(), Error> {
        if held(ctx, self.handle()?)? {
            self.vim.borrow_mut().taken_back();
            return self.reloaded(ctx);
        }
        self.reload(ctx, true)
    }

    /// Another view of the file reads the Server's text, so it waits for
    /// text the Server does not have.
    pub(super) fn stored(&self, ctx: &dyn Calls) -> Result<bool, Error> {
        self.sync(ctx)?;
        Ok(!held(ctx, self.handle()?)?)
    }

    /// A write asks the Server again, as there may be room by now, and
    /// before it adds a last newline that would be refused as well.
    pub(super) fn asked_again(&self, ctx: &dyn Calls) -> Result<bool, Error> {
        self.kept.set(None);
        // Any other answer is found again by the write itself.
        let _ = self.sync(ctx);
        Ok(!held(ctx, self.handle()?)?)
    }

    /// One change back or on that the Server never had, and the text read
    /// again after it.
    fn step_kept(
        &self,
        mut ctx: &dyn Calls,
        back: bool,
    ) -> Result<bool, Error> {
        match self.sync(ctx) {
            // A stale draft has nothing to step; the history says why.
            Err(Error::Stale) => return Ok(false),
            other => other?,
        }
        let stepped = draft::Call(&mut ctx, self.handle()?).step(back)?;
        if stepped {
            self.vim.borrow_mut().stepped_over(back);
            self.reloaded(ctx)?;
        }
        Ok(stepped)
    }

    /// One change back or on; the end of the history is a message. The
    /// changes the Server never had come first.
    pub(super) fn walk(
        &self,
        ctx: &dyn Calls,
        back: bool,
    ) -> Result<(), Error> {
        self.walked(ctx, back, &self.message())
    }

    fn walked(
        &self,
        ctx: &dyn Calls,
        back: bool,
        said: &str,
    ) -> Result<(), Error> {
        let stepped = self.step_kept(ctx, back)?;
        if stepped {
            self.said_again(said);
        }
        // One insert can be more than one change, stored or not.
        if stepped && back && self.vim.borrow_mut().undoes_on() {
            return self.walked(ctx, back, said);
        }
        if stepped {
            return Ok(());
        }
        // Nothing the Server has comes after a change it refused.
        if !back && held(ctx, self.handle()?)? {
            self.fails(NEWEST);
            return Ok(());
        }
        self.start_history(ctx, back)
    }

    /// [`NOT_WRITTEN`], with the name of a file that is not on the screen.
    pub(super) fn not_written_word(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
    ) -> Result<String, Error> {
        let path = if self.stay()?.draft == draft {
            None
        } else {
            self.draft_path(ctx, draft, super::draft_source(ctx, draft)?)?
        };
        Ok(path.map_or_else(
            || NOT_WRITTEN.into(),
            |path| format!("E: \"{path}\" not written: history full"),
        ))
    }

    /// `E162` for a file that is not on the screen, with the reason. The
    /// window it then shows in need not say it again.
    pub(super) fn unsaved_other(
        &self,
        mut ctx: &dyn Calls,
        draft: Rd,
        source: Option<Rd>,
    ) -> Result<String, Error> {
        let mut message = self.draft_path(ctx, draft, source)?.map_or_else(
            || String::from(E37),
            |path| {
                format!(
                    "E162: No write since last change for buffer \"{path}\""
                )
            },
        );
        if holds(ctx, draft)? {
            message.push_str(": history full");
            let h = ctx.open(draft, Rights::READ)?;
            let generation = draft::Call(&mut ctx, h).generation();
            ops::close(ctx, h)?;
            self.kept.set(Some((draft, generation?)));
        }
        Ok(message)
    }

    /// `E37`, with the reason where a write would be refused too.
    pub(super) fn unsaved_word(
        &self,
        ctx: &dyn Calls,
    ) -> Result<String, Error> {
        if !held(ctx, self.handle()?)? {
            return Ok(E37.into());
        }
        Ok("E37: No write since last change: history full (add ! to override)"
            .into())
    }
}
