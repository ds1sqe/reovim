//! Clipboard continuations retain explicit jobs across frames.

use alloc::vec::Vec;
use reovim_client_api::{clipboard, job};
use reovim_kernel_interface::Rights;

use super::{Calls, Editor, Error, Handle, String, ops, reply, resolver};

impl Editor {
    pub(super) fn pasting(
        &self,
        mut ctx: &dyn Calls,
        continuation: u64,
    ) -> Result<(), Error> {
        let started = self
            .clip
            .get()
            .ok_or(Error::Unsupported)
            .and_then(|rd| ctx.open(rd, Rights::READ))
            .and_then(|held| {
                let job = clipboard::Call(&mut ctx, held).start_read();
                ops::shut(ctx, &[held]);
                job
            })
            .and_then(|job| ops::watch(ctx, job));
        match started {
            Ok(held) => {
                self.clipboard_read.replace(Some((continuation, held)));
                self.poll_clipboard(ctx)
            }
            Err(error) => self.pasted(ctx, continuation, Err(error)),
        }
    }

    fn pasted(
        &self,
        ctx: &dyn Calls,
        continuation: u64,
        result: Result<Vec<u8>, Error>,
    ) -> Result<(), Error> {
        let (text, error) = match result {
            Ok(bytes) => (String::from_utf8_lossy(&bytes).into_owned(), None),
            Err(error) => (String::new(), Some(error)),
        };
        let answer = resolver::Reply {
            continuation,
            kind: if error.is_none() { reply::PASTED } else { reply::REFUSED },
            text,
            error: error.map_or(0, |error| error as u64),
        };
        let effect = self.vim.borrow_mut().reply(&answer);
        self.act(ctx, effect)
    }

    pub(super) fn start_clipboard_write(
        &self,
        mut ctx: &dyn Calls,
        text: String,
    ) -> Result<(), Error> {
        let rd = self.clip.get().ok_or(Error::Unsupported)?;
        let held = ctx.open(rd, Rights::WRITE)?;
        let job = clipboard::Call(&mut ctx, held).start_write(text);
        ops::shut(ctx, &[held]);
        let held = ops::watch(ctx, job?)?;
        self.clipboard_writes.borrow_mut().push(held);
        self.poll_clipboard(ctx)
    }

    pub(super) fn write_clipped(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let Some(text) = self.vim.borrow_mut().clipped() else { return Ok(()) };
        match self.start_clipboard_write(ctx, text) {
            Ok(()) => Ok(()),
            Err(Error::Unsupported) => {
                self.says("clipboard: no tool on PATH");
                Ok(())
            }
            Err(Error::Busy) => {
                self.says("clipboard: the tool failed");
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    pub(super) fn poll_clipboard(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let pending = *self.clipboard_read.borrow();
        if let Some((continuation, held)) = pending
            && let Some(result) = completed(ctx, held)
        {
            self.clipboard_read.borrow_mut().take();
            ops::shut(ctx, &[held]);
            self.pasted(ctx, continuation, result)?;
        }
        let pending = self.clipboard_writes.borrow().clone();
        for held in pending {
            self.clipboard_written(ctx, held);
        }
        Ok(())
    }

    fn clipboard_written(&self, ctx: &dyn Calls, held: Handle) {
        let Some(result) = completed(ctx, held) else { return };
        self.clipboard_writes.borrow_mut().retain(|job| *job != held);
        ops::shut(ctx, &[held]);
        if result.is_err() {
            self.says("clipboard: the tool failed");
        }
    }
}

fn completed(
    mut ctx: &dyn Calls,
    held: Handle,
) -> Option<Result<Vec<u8>, Error>> {
    match job::Call(&mut ctx, held).poll() {
        Ok(status) if !status.done => None,
        Ok(status) if status.error.is_empty() => Some(Ok(status.output)),
        Ok(status) => Some(Err(named_error(&status.error))),
        Err(error) => Some(Err(error)),
    }
}

fn named_error(name: &str) -> Error {
    match name {
        "unsupported" => Error::Unsupported,
        "denied" => Error::Denied,
        "invalid" => Error::Invalid,
        "stale" => Error::Stale,
        "closed" => Error::Closed,
        "no space" => Error::NoSpace,
        "gone" => Error::Gone,
        "cancelled" => Error::Cancelled,
        _ => Error::Busy,
    }
}
