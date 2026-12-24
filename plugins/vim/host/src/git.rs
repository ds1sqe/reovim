//! Vim's keys and cursor consume the Git Plugin's public presentation API.

use crate::Editor;
use alloc::{format, string::String};
use reovim_client_api::git;
use reovim_kernel_interface::{Calls, Error, Rights};
use reovim_plugin_vim::Mode;
use reovim_sdk::{cell, ops, walk::ROOT};
use reovim_text_api::history;

impl Editor {
    pub(super) fn git(
        &self,
        ctx: &dyn Calls,
        name: &str,
        count: u64,
    ) -> Result<String, String> {
        match self.git_command(ctx, name, count) {
            Ok(message) => {
                self.says(&message);
                Ok(String::new())
            }
            Err(error) => {
                let message = failure(name, error);
                self.fails(&message);
                Err(message)
            }
        }
    }

    fn git_command(
        &self,
        ctx: &dyn Calls,
        name: &str,
        count: u64,
    ) -> Result<String, Error> {
        // A selection goes on to the next hunk, but is no hunk itself.
        let moves = matches!(name, "GitNextHunk" | "GitPreviousHunk");
        match self.vim.borrow().mode() {
            Mode::Normal => {}
            Mode::Visual(_) if moves => {}
            _ => return Err(Error::Stale),
        }
        let rows = self.sized(ctx)?;
        let view = self.vim.borrow_mut().view(rows);
        let line = self.vim.borrow().position().0 as u64;
        let revision =
            history::Call(&mut &*ctx, self.handle()?).current()?.head;
        let draft = ops::info(ctx, view.over)?.name.ok_or(Error::Invalid)?;
        let node = cell::resolve(ctx, ROOT, &format!("/self/git/{draft}"))?;
        let h = ctx.open(node, Rights::READ.union(Rights::WRITE))?;
        let result = self.git_at(ctx, h, name, revision, line, count);
        let _ = ops::close(ctx, h);
        result
    }

    fn git_at(
        &self,
        ctx: &dyn Calls,
        h: reovim_kernel_interface::Handle,
        name: &str,
        revision: u64,
        line: u64,
        count: u64,
    ) -> Result<String, Error> {
        let mut call = git::Call(&mut &*ctx, h);
        if matches!(name, "GitNextHunk" | "GitPreviousHunk") {
            let target = call.navigate(git::Move {
                revision,
                line,
                count,
                backward: name == "GitPreviousHunk",
            })?;
            self.vim.borrow_mut().goto(&format!("{}:1", target.line + 1));
            return Ok(target.message);
        }
        let selected = git::Selected { revision, line };
        match name {
            "GitStageHunk" => call.stage(selected)?,
            "GitResetHunk" => call.reset(selected)?,
            "GitPreviewHunk" => call.preview(selected)?,
            "GitBlameLine" => call.blame(selected)?,
            "GitBranches" => call.branches()?,
            "GitLog" => call.log()?,
            _ => return Err(Error::Unsupported),
        }
        Ok(String::new())
    }
}

fn failure(name: &str, error: Error) -> String {
    match error {
        Error::NoSpace => format!("{name}: {error:?}"),
        Error::Busy => String::from("Git: work pending"),
        Error::Stale => String::from("Git: stale snapshot or unflushed edits"),
        Error::Invalid => String::from("Git: no hunk at cursor"),
        _ => format!("Git: {error:?}"),
    }
}
