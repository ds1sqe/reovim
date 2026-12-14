//! The Vim host consumes the same versioned diagnostics as the CLI.

use alloc::{format, string::String};

use reovim_client_api::{diagnostics, window};
use reovim_kernel_interface::{Calls, Error, Rd};
use reovim_sdk::{cell, decode, encode, ops, walk::ROOT};

use crate::Editor;

fn node(ctx: &dyn Calls, draft: Rd) -> Result<Rd, Error> {
    let number = ops::info(ctx, draft)?.name.ok_or(Error::Invalid)?;
    cell::resolve(ctx, ROOT, &format!("/self/diagnostics/{number}"))
}

fn snapshot(
    ctx: &dyn Calls,
    draft: Rd,
) -> Result<diagnostics::Snapshot, Error> {
    let rd = node(ctx, draft)?;
    snapshot_at(ctx, rd)
}

fn snapshot_at(
    ctx: &dyn Calls,
    rd: Rd,
) -> Result<diagnostics::Snapshot, Error> {
    decode(&ops::call(
        ctx,
        rd,
        diagnostics::hash(),
        &diagnostics::decl().methods[0],
        encode(&()),
    )?)
}

fn failure_line(ctx: &dyn Calls, rd: Rd) -> Option<String> {
    let h = ctx.open(rd, reovim_kernel_interface::Rights::READ).ok()?;
    let bytes = ops::read(ctx, h, 0, 4096);
    let _ = ops::close(ctx, h);
    let bytes = bytes.ok()?;
    let text = String::from_utf8_lossy(&bytes);
    text.lines().nth(1)?.strip_prefix("error: ").map(String::from)
}

impl Editor {
    pub(super) fn diagnostic(
        &self,
        ctx: &dyn Calls,
        backward: bool,
    ) -> Result<Result<String, String>, Error> {
        let rows = self.sized(ctx)?;
        let view = self.vim.borrow_mut().view(rows);
        let snapshot = match snapshot(ctx, view.over) {
            Ok(snapshot) => snapshot,
            Err(error) => {
                let message = format!("diagnostics: {error:?}");
                self.fails(&message);
                return Ok(Err(message));
            }
        };
        let Some(at) = target(&snapshot, view.cursor, backward) else {
            self.fails("no diagnostics");
            return Ok(Err("no diagnostics".into()));
        };
        let at = usize::try_from(at).map_err(|_| Error::Invalid)?;
        let mut vim = self.vim.borrow_mut();
        let prefix = vim.text().get(..at).ok_or(Error::Invalid)?;
        let line = prefix.bytes().filter(|&byte| byte == b'\n').count() + 1;
        let col = prefix.rfind('\n').map_or(at + 1, |i| at - i);
        vim.goto(&format!("{line}:{col}"));
        drop(vim);
        self.says("");
        Ok(Ok(String::new()))
    }

    /// Take the latest diagnostic lookup for the service line. An absent
    /// provider is normal. A refusal must not prevent drawing the draft.
    ///
    /// ```
    /// use reovim_plugin_vim_host::Editor;
    /// assert_eq!(Editor::new().take_diagnostic_lookup(), None);
    /// ```
    pub fn take_diagnostic_lookup(&self) -> Option<Result<(), Error>> {
        self.diagnostic_lookup.take()
    }

    pub(super) fn diagnostic_line(
        &self,
        ctx: &dyn Calls,
        view: &window::View,
    ) -> Option<String> {
        let found = node(ctx, view.over);
        // Missing names include drafts with no matching producer.
        let status = match found {
            Ok(_) | Err(Error::Invalid | Error::Unsupported) => Ok(()),
            Err(error) => Err(error),
        };
        self.diagnostic_lookup.set(Some(status));
        let node = found.ok()?;
        let snapshot = match snapshot_at(ctx, node) {
            Ok(snapshot) => snapshot,
            Err(Error::Busy) => return None,
            Err(_) => return failure_line(ctx, node),
        };
        let vim = self.vim.borrow();
        let at = usize::try_from(view.cursor).ok()?;
        let before = vim.text().get(..at)?;
        let after = vim.text().get(at..)?;
        let from = before.rfind('\n').map_or(0, |i| i + 1) as u64;
        let to = (at + after.find('\n').unwrap_or(after.len())) as u64;
        let record = snapshot
            .records
            .iter()
            .filter(|record| record.from <= to && record.to >= from)
            .min_by_key(|record| record.severity)?;
        Some(record.message.chars().map(inert).collect())
    }
}

fn inert(ch: char) -> char {
    if ch.is_control() { ' ' } else { ch }
}

fn target(
    snapshot: &diagnostics::Snapshot,
    at: u64,
    backward: bool,
) -> Option<u64> {
    let positions = || snapshot.records.iter().map(|record| record.from);
    if backward {
        positions()
            .filter(|&position| position < at)
            .max()
            .or_else(|| positions().max())
    } else {
        positions()
            .filter(|&position| position > at)
            .min()
            .or_else(|| positions().min())
    }
}

#[cfg(test)]
mod tests;
