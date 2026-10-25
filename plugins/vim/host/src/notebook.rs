//! Notebook commands use the active draft and cursor owned by this host.

use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;

use reovim_client_api::{draft, execution, notebook};
use reovim_kernel_interface::{Calls, Error, Rd};
use reovim_sdk::{cell, decode, encode, ops, walk::ROOT};

use crate::{Editor, Stay};

pub struct Continuation {
    execution: Rd,
    node: Rd,
    over: Rd,
    cursor: u64,
    generation: u64,
    stay: Rc<Stay>,
    method: usize,
}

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
            "FipeRun" => (8, encode(&view.cursor)),
            "FipeRunNext" => (9, encode(&view.cursor)),
            "FipeRunAll" => (10, encode(&())),
            _ => return Err(Error::Unsupported),
        };
        let generation = version(ctx, view.over)?;
        let execution: Rd = decode(&ops::call(
            ctx,
            node,
            notebook::hash(),
            &notebook::decl().methods[method],
            input,
        )?)?;
        self.notebooks.borrow_mut().push(Continuation {
            execution,
            node,
            over: view.over,
            cursor: view.cursor,
            generation,
            stay: self.stay()?,
            method,
        });
        self.says("");
        Ok(Ok(String::new()))
    }

    /// Observe finished notebook commands outside frame construction.
    ///
    /// ```no_run
    /// # fn tick(editor: &reovim_plugin_vim_host::Editor,
    /// # ctx: &dyn reovim_kernel_interface::Calls) {
    /// editor.notebook_completed(ctx);
    /// # }
    /// ```
    pub fn notebook_completed(&self, ctx: &dyn Calls) {
        completed(self, ctx);
    }

    fn notebook_poll(
        &self,
        ctx: &dyn Calls,
        pending: &Continuation,
    ) -> Result<(), Error> {
        let reply: Rd = decode(&ops::call(
            ctx,
            pending.execution,
            execution::hash(),
            &execution::decl().methods[1],
            encode(&()),
        )?)?;
        let bytes = ops::bytes(ctx, reply)?;
        let run = match pending.method {
            9 => {
                let next: notebook::Next = decode(&bytes)?;
                self.notebook_next(ctx, pending, next.at)?;
                next.run
            }
            10 => {
                let cells: notebook::Cells = decode(&bytes)?;
                let last = cells.runs.last().ok_or(Error::Invalid)?;
                let reply: Rd = decode(&ops::call(
                    ctx,
                    pending.node,
                    notebook::hash(),
                    &notebook::decl().methods[3],
                    encode(&last.cell),
                )?)?;
                decode(&ops::bytes(ctx, reply)?)?
            }
            _ => decode(&bytes)?,
        };
        if !Rc::ptr_eq(&pending.stay, &self.stay()?) {
            return Ok(());
        }
        match outcome(&run) {
            Ok(text) => self.says(&text),
            Err(text) => self.fails(&text),
        }
        Ok(())
    }

    fn notebook_next(
        &self,
        ctx: &dyn Calls,
        pending: &Continuation,
        at: u64,
    ) -> Result<(), Error> {
        if !Rc::ptr_eq(&pending.stay, &self.stay()?) {
            return Ok(());
        }
        let rows = self.sized(ctx)?;
        let view = self.vim.borrow_mut().view(rows);
        if view.over != pending.over
            || view.cursor != pending.cursor
            || version(ctx, view.over)? != pending.generation
        {
            return Ok(());
        }
        self.next_cell(at, pending.cursor)
    }

    pub(super) fn notebook_input(
        &self,
        ctx: &dyn Calls,
        press: reovim_client_api::keyboard::Press,
    ) -> Result<(), Error> {
        let at = self.queue.borrow().len();
        self.queue.borrow_mut().push_back(crate::Input {
            press,
            origin: crate::TYPED,
            released: false,
        });
        self.notebook_cut(ctx, at)?;
        Ok(())
    }

    pub(super) fn notebook_cut(
        &self,
        ctx: &dyn Calls,
        at: usize,
    ) -> Result<bool, Error> {
        let typed = self.queue.borrow().get(at).is_some_and(|input| {
            input.origin == crate::TYPED
                && input.press.key == crate::Key::Ctrl('c').code()
        });
        if !typed || !self.notebook_interrupt(ctx)? {
            return Ok(false);
        }
        let input = self.queue.borrow_mut().remove(at).ok_or(Error::Invalid)?;
        self.observed(&input);
        self.vim.borrow_mut().consumed(input);
        Ok(true)
    }

    fn notebook_interrupt(&self, ctx: &dyn Calls) -> Result<bool, Error> {
        let rows = self.sized(ctx)?;
        let draft = self.vim.borrow_mut().view(rows).over;
        if draft == crate::NONE {
            return Ok(false);
        }
        let Some(name) = ops::info(ctx, draft)?.name else { return Ok(false) };
        let path = format!("/self/notebook/{name}/execution");
        let Ok(rd) = cell::resolve(ctx, ROOT, &path) else { return Ok(false) };
        let bytes = ops::call(
            ctx,
            rd,
            execution::hash(),
            &execution::decl().methods[0],
            encode(&()),
        );
        let state: execution::State = match bytes {
            Ok(bytes) => decode(&bytes)?,
            Err(Error::Gone | Error::Stale) => return Ok(false),
            Err(error) => return Err(error),
        };
        if !matches!(state.phase.as_str(), "queued" | "preparing" | "running") {
            return Ok(false);
        }
        ops::call(
            ctx,
            rd,
            execution::hash(),
            &execution::decl().methods[2],
            encode(&()),
        )?;
        Ok(true)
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

fn version(ctx: &dyn Calls, rd: Rd) -> Result<u64, Error> {
    decode(&ops::call(
        ctx,
        rd,
        draft::hash(),
        &draft::decl().methods[3],
        encode(&()),
    )?)
}

fn completed(editor: &Editor, ctx: &dyn Calls) {
    let pending = core::mem::take(&mut *editor.notebooks.borrow_mut());
    for continuation in pending {
        match editor.notebook_poll(ctx, &continuation) {
            Err(Error::Busy) => {
                editor.notebooks.borrow_mut().push(continuation);
            }
            Err(Error::Stale | Error::Gone) | Ok(()) => {}
            Err(error) => editor.fails(&format!("notebook: {error:?}")),
        }
    }
}
