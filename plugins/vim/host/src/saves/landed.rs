//! What the row says of a write that landed.

use alloc::{format, string::String};
use core::fmt::Write as _;

use reovim_client_api::one_line;

use super::{Calls, Content, Editor, Error, Rd, Writing};
use crate::peers::theirs;

/// The write went over an edit that this editor never showed. The edit is
/// still in the shared history.
const OVER: &str = "written over edits elsewhere: u shows them";

/// What a write does with the text of other Clients.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Others {
    None,
    /// It saves text that another Client made.
    Saved,
    /// It takes the place of an edit that this editor never showed.
    Replaced,
    /// So it does, as `keep` had put the text over that edit.
    Kept(u64),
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

impl Editor {
    /// What a write of `content` that begins now does with them. One to
    /// another `target` leaves the text in the file.
    pub(super) fn others(
        &self,
        ctx: &dyn Calls,
        content: Content,
        target: Option<Rd>,
    ) -> Others {
        if let (None, Content::Buffer(draft)) = (target, content)
            && let Some(edit) = self.unwritten.borrow().kept.get(&draft)
        {
            return Others::Kept(*edit);
        }
        Others::of(ctx, content)
    }

    /// Text that `keep` put over an edit elsewhere is on the disk. A quit
    /// that came with the save stays this once, so that the row is read
    /// while `u` can still show that edit.
    pub(super) fn kept_landed(
        &self,
        ctx: &dyn Calls,
        write: &mut Writing,
    ) -> Result<(), Error> {
        let (Others::Kept(edit), Some(draft)) = (write.others, write.draft())
        else {
            return Ok(());
        };
        // A later edit can be over another one by now.
        let said = |at: &Rd, over: &mut u64| (*at, *over) == (draft, edit);
        self.unwritten.borrow_mut().kept.retain(|at, over| !said(at, over));
        if write.quit.take().is_some() { self.drop_typed(ctx) } else { Ok(()) }
    }

    /// How the row of a landed write begins. A batch says at its end which
    /// files were written over an edit.
    pub(super) fn over_row(
        &self,
        ctx: &dyn Calls,
        write: &mut Writing,
    ) -> &'static str {
        match write.others {
            Others::None => return "written",
            Others::Saved => return "written, with another Client's changes",
            Others::Replaced | Others::Kept(_) => {}
        }
        let name = self.write_name(ctx, write);
        let Some(batch) = write.batch.as_mut() else { return OVER };
        batch.over.push(name);
        write.others = Others::None;
        "written"
    }

    pub(super) fn written(&self, row: &str, directory: &str, partial: &str) {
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
            self.says(row);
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
        self.says(&one_line(&message));
    }
}
