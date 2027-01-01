//! What the row says of a write that landed.

use alloc::{collections::BTreeMap, format, string::String};
use core::fmt::Write as _;

use reovim_client_api::one_line;

use super::{Calls, Content, Editor, Error, Rd, Writing};
use crate::peers::theirs;

/// The write went over an edit that this editor never showed. The edit is
/// still in the shared history.
const OVER: &str = "written over edits elsewhere: u shows them";
/// So it is with some lines, but the text shown stays behind that edit and
/// `u` does not lead to it.
const LINES_OVER: &str = "written over edits elsewhere";

/// What a write does with the text of other Clients.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Others {
    None,
    /// It saves text that another Client made.
    Saved,
    /// It takes the place of an edit that this editor never showed.
    Replaced,
    /// So it does, as `keep` had put the text of this draft over that edit.
    Kept(Rd, u64),
}

/// What a row said that a person may not have read yet.
#[derive(Default)]
pub struct Unread {
    pub row: String,
    /// By draft, the edit elsewhere that the save wrote over.
    pub edits: BTreeMap<Rd, u64>,
    /// The row has been painted. Keys typed before that may still come.
    pub painted: bool,
}

impl Others {
    fn of(ctx: &dyn Calls, content: Content) -> Self {
        match content {
            Content::Buffer(draft) if theirs(ctx, draft) == Ok(true) => {
                Self::Saved
            }
            _ => Self::None,
        }
    }
}

/// The draft whose own file a write of `content` goes to.
pub(super) const fn draft_of(
    target: Option<Rd>,
    content: Content,
) -> Option<Rd> {
    match (target, content) {
        (None, Content::Buffer(draft)) | (_, Content::Partial(draft)) => {
            Some(draft)
        }
        _ => None,
    }
}

impl Editor {
    /// What a write of `content` that begins now does with them. One to
    /// another `target` leaves the text in the file.
    pub(super) fn others(
        &self,
        ctx: &dyn Calls,
        content: Content,
        target: Option<Rd>,
    ) -> Others {
        let draft = draft_of(target, content);
        let kept = &self.unwritten.borrow().kept;
        let edit = draft.and_then(|draft| Some((draft, *kept.get(&draft)?)));
        edit.map_or_else(
            || Others::of(ctx, content),
            |(draft, edit)| Others::Kept(draft, edit),
        )
    }

    /// Text that `keep` put over an edit elsewhere is on the disk. The next
    /// quit stays unless the row has been painted before it was typed.
    pub(super) fn kept_landed(&self, write: &Writing) {
        let Others::Kept(draft, edit) = write.others else { return };
        // A later edit can be over another one by now.
        let said = |at: &Rd, over: &mut u64| (*at, *over) == (draft, edit);
        let left = &mut *self.unwritten.borrow_mut();
        left.kept.retain(|at, over| !said(at, over));
        left.over.painted = false;
        left.over.row = OVER.into();
        left.over.edits.insert(draft, edit);
    }

    /// Whether a quit stays this once, as nobody can have read yet that a
    /// save wrote over an edit elsewhere. The disk has lost that text, and
    /// its undo can go with the editor.
    pub(super) fn stays_to_tell(&self, ctx: &dyn Calls) -> Result<bool, Error> {
        let over = core::mem::take(&mut self.unwritten.borrow_mut().over);
        if over.edits.is_empty() {
            return Ok(false);
        }
        self.vim.borrow_mut().unpicked();
        if self.message() != over.row {
            self.says(&over.row);
        }
        self.publish_message(ctx)?;
        self.drop_typed(ctx)?;
        Ok(true)
    }

    /// Whether a row about text of another Client that a save wrote over
    /// has not been painted yet.
    ///
    /// ```
    /// let editor = reovim_plugin_vim_host::Editor::new();
    /// assert!(!editor.row_unpainted());
    /// ```
    #[must_use]
    pub fn row_unpainted(&self) -> bool {
        let over = &self.unwritten.borrow().over;
        !over.edits.is_empty() && !over.painted
    }

    /// The terminal has a frame with this `last` row, which can show a
    /// message longer than the editor has it. `run` tells that the editor
    /// was given each key read before the frame: a quit typed later
    /// leaves at once.
    ///
    /// ```
    /// let editor = reovim_plugin_vim_host::Editor::new();
    /// editor.frame_painted("written", true);
    /// ```
    pub fn frame_painted(&self, last: &str, run: bool) {
        if self.unwritten.borrow().over.edits.is_empty() {
            return;
        }
        let idle = self.queue.borrow().is_empty() && self.nothing_waits();
        let over = &mut self.unwritten.borrow_mut().over;
        over.painted |= last.contains(&*over.row);
        if over.painted && run && idle {
            over.edits.clear();
        }
    }

    /// How the row of a landed write begins. A batch says at its end which
    /// files were written over an edit.
    pub(super) fn over_row(
        &self,
        ctx: &dyn Calls,
        write: &mut Writing,
    ) -> &'static str {
        if write.appends {
            return "appended";
        }
        match write.others {
            Others::None => return "written",
            Others::Saved => return "written, with another Client's changes",
            Others::Replaced
                if matches!(write.content, Content::Partial(_)) =>
            {
                return LINES_OVER;
            }
            Others::Replaced | Others::Kept(..) => {}
        }
        let name = self.write_name(ctx, write);
        let Some(batch) = write.batch.as_mut() else { return OVER };
        batch.over.push(name);
        write.others = Others::None;
        "written"
    }

    pub(super) fn written(
        &self,
        ctx: &dyn Calls,
        write: &Writing,
        row: &str,
        directory: &str,
        partial: &str,
    ) {
        // A later ordinary write in :wa must not hide the directory.
        let mut state = self.save_state.borrow_mut();
        let path = if directory.is_empty() {
            state.directory.clone()
        } else {
            format!("{}/", self.directory_name(directory))
        };
        if state.directory.is_empty() {
            state.directory.clone_from(&path);
        }
        drop(state);
        if path.is_empty() && partial.is_empty() {
            self.landed(ctx, write, row);
            return;
        }
        let mut message = String::from(row);
        if !path.is_empty() {
            let _ = write!(message, "; made directory {path}");
        }
        if !partial.is_empty() {
            let _ = write!(
                message,
                " (could not remove an earlier partial copy {partial})"
            );
        }
        self.landed(ctx, write, &one_line(&message));
    }
}
