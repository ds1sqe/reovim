//! What the row says of a write that landed.

use alloc::{format, string::String};
use core::fmt::Write as _;

use reovim_client_api::one_line;

use super::{Calls, Content, Editor, Writing};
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
}

impl Others {
    pub(super) fn of(ctx: &dyn Calls, content: Content) -> Self {
        match content {
            Content::Buffer(draft) if theirs(ctx, draft) == Ok(true) => {
                Self::Saved
            }
            _ => Self::None,
        }
    }
}

impl Editor {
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
            Others::Replaced => {}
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
