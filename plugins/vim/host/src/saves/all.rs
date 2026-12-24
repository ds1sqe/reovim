//! `:wa` and its kin write one changed Buffer after another.

use alloc::collections::VecDeque;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use super::stop::{self, text_now};
use super::{Calls, Editor, Error, Rd};
use crate::{draft_source, named};

/// Carries the last reported refusal through later successful writes.
pub(super) struct Batch {
    pub remaining: VecDeque<Rd>,
    force: bool,
    pub failure: Option<String>,
    /// A write was refused or failed. A Buffer that was passed over
    /// because it has no name does not count.
    pub lost: bool,
    /// The files whose write replaced an edit never shown here.
    pub over: Vec<String>,
}

impl Batch {
    // Publish the last refusal at completion so later "written" messages
    // cannot hide it on the notification row. Each refusal is emitted once.
    pub fn refused(
        &mut self,
        editor: &Editor,
        ctx: &dyn Calls,
        error: String,
    ) -> Result<(), Error> {
        if let Some(previous) = self.failure.replace(error) {
            editor.fails(&previous);
            editor.publish_message(ctx)?;
        }
        Ok(())
    }

    fn not_started(
        &mut self,
        editor: &Editor,
        ctx: &dyn Calls,
        draft: Rd,
        current: Rd,
    ) -> Result<(), Error> {
        if draft != current || !editor.unnamed()? {
            self.lost = true;
            editor.not_written(ctx, editor.file_name(ctx, draft), None)?;
        }
        let error = String::from(editor.vim.borrow().notice().2);
        self.refused(editor, ctx, error)
    }
}

impl Editor {
    pub(crate) fn save_all(
        &self,
        ctx: &dyn Calls,
        bang: bool,
    ) -> Result<bool, Error> {
        if !self.repl_writable() {
            return self.save_asked(ctx, "", Ok(false));
        }
        let current = self.vim.borrow().buffer().ok_or(Error::Closed)?;
        let remaining: VecDeque<_> = self
            .file_drafts(ctx, Some(current))?
            .into_iter()
            .map(|(draft, _)| draft)
            .filter(|draft| !self.owns_directory_draft(*draft))
            .collect();
        let asked = self.changed_names(ctx, &remaining);
        let refused = |(draft, name)| (name, text_now(ctx, draft));
        if self.save_unfinished() {
            self.drop_typed(ctx)?;
            self.left_unwritten(asked.into_iter().map(refused));
            return Ok(false);
        }
        {
            let left = &mut *self.unwritten.borrow_mut();
            (left.asked, left.stopped) = (asked, false);
        }
        let batch = Batch {
            remaining,
            force: bang,
            failure: None,
            lost: false,
            over: Vec::new(),
        };
        advance(self, ctx, batch)
    }

    /// Whether this Buffer has no file and no name to make one of.
    fn unnamed(&self) -> Result<bool, Error> {
        let source = self.vim.borrow().source();
        Ok(source.is_none() && self.stay()?.name.is_none())
    }

    fn write_candidate(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
        current: Rd,
        bang: bool,
    ) -> Result<bool, Error> {
        if !self.unsaved_draft(ctx, draft)? {
            return Ok(true);
        }
        if draft != current {
            return self.start_other(ctx, draft, bang);
        }
        if self.unnamed()? {
            self.fails(&format!(
                "E141: No file name for buffer {}",
                named(ctx, draft)?
            ));
            return Ok(false);
        }
        self.start_write(ctx, bang)
    }

    /// A write that answered `Stale`: W12 said of that draft, its own
    /// marked stale as any refused flush marks it.
    fn write_failed(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
        current: Rd,
        error: Error,
    ) -> Result<bool, Error> {
        if error != Error::Stale {
            let source = draft_source(ctx, draft)?;
            let error = format!("{error:?}");
            self.fails(&self.write_refusal(ctx, source, &error));
            return Ok(false);
        }
        if draft == current {
            self.stale(ctx, None, |_| Err(Error::Stale))?;
        }
        self.warn_stale(ctx, Some(draft))?;
        Ok(false)
    }
}

pub(super) fn advance(
    editor: &Editor,
    ctx: &dyn Calls,
    mut batch: Batch,
) -> Result<bool, Error> {
    let current = editor.vim.borrow().buffer().ok_or(Error::Closed)?;
    while !editor.link_lost()
        && let Some(draft) = batch.remaining.pop_front()
    {
        editor.starting_candidate.set(true);
        let result = editor.write_candidate(ctx, draft, current, batch.force);
        editor.starting_candidate.set(false);
        let success = match result {
            Ok(success) => success,
            Err(error) => editor.write_failed(ctx, draft, current, error)?,
        };
        editor.not_left(draft);
        if !success {
            batch.not_started(editor, ctx, draft, current)?;
            continue;
        }
        if let Some(write) = editor.writing.borrow_mut().as_mut() {
            write.batch = Some(batch);
            return Ok(true);
        }
    }
    // Said last, so that no later "written" hides it.
    let files = match &*batch.over {
        [] => None,
        [name] => Some(stop::cut(name)),
        names => Some(format!("{} files", names.len())),
    };
    if let Some(files) = files {
        editor
            .says(&format!("{files}: edits elsewhere replaced, u shows them"));
        editor.publish_message(ctx)?;
    }
    if let Some(error) = batch.failure {
        let held_quit = editor.held_quit.get();
        editor.fails(&error);
        editor.save_finished(ctx, error)?;
        if batch.lost {
            // Keys can also have come since the refusal.
            editor.drop_typed(ctx)?;
        } else {
            editor.held_quit.set(held_quit);
        }
        return Ok(false);
    }
    Ok(true)
}
