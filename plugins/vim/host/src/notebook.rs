//! Notebook commands use the active draft and cursor owned by this host.

use alloc::format;
use alloc::string::String;

use reovim_client_api::notebook;
use reovim_kernel_interface::{Calls, Error, Rd};
use reovim_sdk::{cell, decode, encode, ops, walk::ROOT};

use crate::Editor;

impl Editor {
    pub(super) fn notebook(
        &self,
        ctx: &dyn Calls,
        name: &str,
    ) -> Result<Result<String, String>, Error> {
        if name == "FipeRepl" {
            return self.repl_command(ctx);
        }
        let repl = self.is_repl();
        if repl && name == "FipeRestart" {
            return self.repl_restart(ctx);
        }
        if repl {
            let message = "REPL: use Enter at the final entry to submit";
            self.fails(message);
            return Ok(Err(message.into()));
        }
        let rows = self.sized(ctx)?;
        let view = self.vim.borrow_mut().view(rows);
        let draft = ops::info(ctx, view.over)?.name.ok_or(Error::Invalid)?;
        let node =
            cell::resolve(ctx, ROOT, &format!("/self/notebook/{draft}"))?;
        if name == "FipeRestart" {
            ops::call(
                ctx,
                node,
                notebook::hash(),
                &notebook::decl().methods[4],
                encode(&()),
            )?;
            self.says("");
            return Ok(Ok(String::new()));
        }
        let (method, input) = match name {
            "FipeRun" => (1, encode(&view.cursor)),
            "FipeRunNext" => (5, encode(&view.cursor)),
            "FipeRunAll" => (6, encode(&())),
            _ => return Err(Error::Unsupported),
        };
        let reply: Rd = decode(&ops::call(
            ctx,
            node,
            notebook::hash(),
            &notebook::decl().methods[method],
            input,
        )?)?;
        let bytes = ops::bytes(ctx, reply)?;
        let run = match name {
            "FipeRunNext" => {
                let next: notebook::Next = decode(&bytes)?;
                self.next_cell(next.at, view.cursor)?;
                next.run
            }
            "FipeRunAll" => {
                let cells: notebook::Cells = decode(&bytes)?;
                let last = cells.runs.last().ok_or(Error::Invalid)?;
                let reply: Rd = decode(&ops::call(
                    ctx,
                    node,
                    notebook::hash(),
                    &notebook::decl().methods[3],
                    encode(&last.cell),
                )?)?;
                decode(&ops::bytes(ctx, reply)?)?
            }
            _ => decode(&bytes)?,
        };
        let result = outcome(&run);
        match &result {
            Ok(text) => self.says(text),
            Err(text) => self.fails(text),
        }
        Ok(result)
    }

    fn next_cell(&self, at: u64, previous: u64) -> Result<(), Error> {
        if at == previous {
            return Ok(());
        }
        let at = usize::try_from(at).map_err(|_| Error::Invalid)?;
        let mut vim = self.vim.borrow_mut();
        let prefix = vim.text().get(..at).ok_or(Error::Invalid)?;
        let line = prefix.bytes().filter(|&b| b == b'\n').count() + 1;
        vim.goto(&format!("{line}:1"));
        Ok(())
    }
}

fn outcome(run: &notebook::Run) -> Result<String, String> {
    if run.result.tier == 0 {
        return Ok(String::new());
    }
    let text = format!(
        "{}{}{}",
        String::from_utf8_lossy(&run.result.output),
        run.result.diagnostics,
        run.result.fault,
    );
    Err(text.trim_end_matches('\n').into())
}
