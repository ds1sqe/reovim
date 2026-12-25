//! One History continuation owns later input until result collection. So
//! does a move to rows of a paged view that the server has yet to send.

use reovim_plugin_vim::PageWant;

use super::{Editor, NEWEST, OLDEST, STALE, String, format};
use reovim_kernel_interface::{Calls, Error, Handle, Op, Out, Reply, Token};
use reovim_sdk::decode;
use reovim_text_api::history;

/// What the row says while keys wait, before how many.
const WAITING: &str = "waiting for write";
/// The levels of an error and of a warning among the messages.
const ERROR: u8 = 3;
const WARNING: u8 = 4;

/// While the model waits: the level and text of the message whose row its
/// word took.
pub type Held = (u8, String);

enum Stage {
    Submit,
    Waiting(Token),
}

/// One accepted History command and its unconsumed reply.
pub struct History {
    h: Handle,
    back: bool,
    /// The state the draft shows, which an undo takes back.
    from: u64,
    stage: Stage,
    deferred: bool,
    /// What the row says of the undo a refused block insert asks for;
    /// nothing for a typed one.
    said: String,
    /// The rows a move waits for. It asks for no undo then.
    page: Option<PageWant>,
}

impl History {
    fn operation(&self) -> Op {
        match self.stage {
            Stage::Submit => Op::Call {
                h: self.h,
                api: history::hash(),
                method: if self.back { 2 } else { 3 },
                input: super::Vec::new(),
            },
            Stage::Waiting(token) => Op::Ask { token },
        }
    }

    fn received(&mut self, reply: Reply<Out>) -> Option<Result<(), Error>> {
        match reply {
            Reply::Pending(token) => {
                self.stage = Stage::Waiting(token);
                self.deferred = true;
                None
            }
            // This concrete provider refuses Busy before accepting a command.
            Reply::Ready(Err(Error::Busy))
                if matches!(self.stage, Stage::Submit) =>
            {
                self.deferred = true;
                None
            }
            Reply::Ready(Ok(Out::Bytes(bytes))) => Some(decode(&bytes)),
            Reply::Ready(Ok(_)) => Some(Err(Error::Invalid)),
            Reply::Ready(Err(error)) => Some(Err(error)),
        }
    }
}

impl Editor {
    /// Whether the keys wait until another server has done an undo or has the
    /// edits before one.
    ///
    /// ```
    /// let editor = reovim_plugin_vim_host::Editor::new();
    /// assert!(!editor.awaits_model());
    /// ```
    #[must_use]
    pub fn awaits_model(&self) -> bool {
        self.commanded.attached()
            && (self.history.borrow().is_some()
                || self.model_held.borrow().is_some())
    }

    pub(super) fn wait_for_model(
        &self,
        mut ctx: &dyn Calls,
    ) -> Result<bool, Error> {
        let status = reovim_client_api::draft::Call(&mut ctx, self.handle()?)
            .status()?;
        if status.held {
            self.draining.set(true);
            self.model_waits();
            // What the server made of an edit is taken over here.
            self.sync(ctx)?;
            return Ok(true);
        }
        let Some((level, said)) = self.model_held.take() else {
            return Ok(false);
        };
        if self.refused_later(ctx)? {
            return Ok(false);
        }
        self.reloaded(ctx)?;
        if status.error == STALE {
            self.warn_stale(ctx, None)?;
        } else if !self.message().starts_with(WAITING) {
            // It came meanwhile, and stays.
        } else if said.is_empty() {
            self.waits_no_more(ctx)?;
        } else {
            match level {
                ERROR => self.said_again(&said),
                WARNING => self.vim.borrow_mut().warn(&said),
                _ => self.says(&said),
            }
        }
        self.publish_message(ctx)?;
        Ok(false)
    }

    /// Say that the model waits. A message that came meanwhile stays.
    fn model_waits(&self) {
        let first = self.model_held.borrow().is_none();
        if first {
            self.model_held.replace(Some(self.before_waiting()));
        }
        if first || self.message().starts_with(WAITING) {
            self.history_waiting();
        }
    }

    pub(super) fn start_history(
        &self,
        ctx: &dyn Calls,
        back: bool,
    ) -> Result<(), Error> {
        if self.history.borrow().is_some() {
            return Err(Error::Busy);
        }
        self.history.replace(Some(History {
            h: self.handle()?,
            back,
            from: self.head(ctx)?,
            stage: Stage::Submit,
            deferred: false,
            said: self.before_waiting().1,
            page: None,
        }));
        self.poll_history(ctx).map(|_| ())
    }

    /// Move in a paged view. Where the rows are late the keys wait: at the
    /// old place they would change another part of the file.
    pub(super) fn page_move(
        &self,
        ctx: &dyn Calls,
        want: PageWant,
    ) -> Result<(), Error> {
        let read = self.page_read(ctx, &want);
        if !self.page_late(ctx, read)? {
            return read;
        }
        self.history.replace(Some(History {
            h: self.handle()?,
            back: false,
            from: 0,
            stage: Stage::Submit,
            deferred: true,
            said: self.before_waiting().1,
            page: Some(want),
        }));
        self.draining.set(true);
        self.history_waiting();
        Ok(())
    }

    /// Whether the rows that `read` is about can still come: edits are on
    /// their way, before which the server's rows are old, or it is silent.
    fn page_late(
        &self,
        mut ctx: &dyn Calls,
        read: Result<(), Error>,
    ) -> Result<bool, Error> {
        if read != Err(Error::Busy) || !self.commanded.attached() {
            return Ok(false);
        }
        let status = reovim_client_api::draft::Call(&mut ctx, self.handle()?)
            .status()?;
        Ok(status.pending || self.unanswered(ctx))
    }

    /// Ask again for the page `want`, and say whether it is still late.
    fn poll_page(
        &self,
        ctx: &dyn Calls,
        want: PageWant,
        held: History,
    ) -> Result<bool, Error> {
        let read = self.page_read(ctx, &want);
        if !self.page_late(ctx, read)? {
            return self.page_came(ctx, &held.said, read).map(|()| false);
        }
        self.history.replace(Some(History { page: Some(want), ..held }));
        self.history_waiting();
        Ok(true)
    }

    /// The end of the wait for a page. The keys behind a move that is
    /// refused after all are for the place it did not come to.
    fn page_came(
        &self,
        ctx: &dyn Calls,
        said: &str,
        read: Result<(), Error>,
    ) -> Result<(), Error> {
        if let Err(error) = read {
            self.drop_typed(ctx)?;
            self.failed_effect(ctx, "screen motion", error)?;
        } else if said.is_empty() {
            self.waits_no_more(ctx)?;
        } else {
            self.said_again(said);
        }
        self.publish_message(ctx)?;
        self.tail();
        Ok(())
    }

    /// Give up the wait for a page at a typed Ctrl-C.
    pub(super) fn stop_page(&self, ctx: &dyn Calls) -> Result<bool, Error> {
        let page = |wait: &mut History| wait.page.is_some();
        let stopped = self.history.borrow_mut().take_if(page).is_some();
        if stopped {
            self.waits_no_more(ctx)?;
        }
        Ok(stopped)
    }

    fn poll_history(&self, ctx: &dyn Calls) -> Result<bool, Error> {
        let Some(mut history) = self.history.borrow_mut().take() else {
            return Ok(false);
        };
        if self.refused_later(ctx)? {
            self.vim.borrow_mut().history_refused();
            return Ok(false);
        }
        if let Some(want) = history.page.take() {
            return self.poll_page(ctx, want, history);
        }
        let reply = ctx.submit(history.operation());
        let Some(result) = history.received(reply) else {
            self.history.replace(Some(history));
            self.history_waiting();
            return Ok(true);
        };
        self.draining.set(self.draining.get() || history.deferred);
        self.finish_history(ctx, &history, result)?;
        // An undo of more than one step waits again, and what it holds is
        // no wait of the model, whose end would clear the row.
        Ok(self.history.borrow().is_some())
    }

    /// Tell the engine which state the step went over, and where it is.
    fn crossed(&self, ctx: &dyn Calls, history: &History) -> Result<(), Error> {
        let to = self.head(ctx)?;
        self.theirs_shown(self.stay()?.draft, to);
        let mut vim = self.vim.borrow_mut();
        vim.numbered(history.from);
        vim.crossed(if history.back { history.from } else { to }, to);
        Ok(())
    }

    fn finish_history(
        &self,
        ctx: &dyn Calls,
        history: &History,
        result: Result<(), Error>,
    ) -> Result<(), Error> {
        if result.is_err() {
            self.vim.borrow_mut().history_refused();
        } else {
            self.crossed(ctx, history)?;
        }
        self.reloaded(ctx)?;
        let end = if history.back { OLDEST } else { NEWEST };
        match result {
            Err(Error::Invalid) => self.fails(end),
            Ok(()) if history.deferred && history.said.is_empty() => {
                self.waits_no_more(ctx)?;
            }
            Ok(()) => self.said_again(&history.said),
            Err(Error::Stale) => {
                self.warn_stale(ctx, None)?;
            }
            Err(error) => self.fails(&format!("E: history: {error:?}")),
        }
        if history.back && result.is_ok() && self.vim.borrow_mut().undoes_on() {
            return self.start_history(ctx, true);
        }
        // As at the end of its key, before the next one runs: a refusal
        // drops what a macro fed, and not the repeat typed behind it.
        self.publish_message(ctx)?;
        self.tail();
        Ok(())
    }

    /// After a step the row says what it `said` before: an insert that is
    /// refused at Escape is taken back by one.
    pub(super) fn said_again(&self, said: &str) {
        if self.message() == said {
            return;
        }
        if said.is_empty() {
            self.says("");
            return;
        }
        self.fails(said);
        // It rang when it was refused: no later key is dropped.
        self.vim.borrow_mut().rung();
    }

    /// The level and text to come back to after a wait. The word of
    /// another wait is none.
    fn before_waiting(&self) -> (u8, String) {
        let vim = self.vim.borrow();
        let (_, level, said) = vim.notice();
        let said = if said.starts_with(WAITING) { "" } else { said };
        (level, said.into())
    }

    /// Take back what [`Self::history_waiting`] said.
    fn waits_no_more(&self, ctx: &dyn Calls) -> Result<(), Error> {
        self.says("");
        let row = self.messages.borrow();
        row.dismiss(ctx, row.sequence())
    }

    fn history_waiting(&self) {
        let queued = self.queue.borrow().len();
        let message = if queued == 0 {
            String::from(WAITING)
        } else {
            format!("{WAITING} ({queued} queued)")
        };
        if self.message() != message {
            self.says(&message);
        }
    }

    pub(super) fn queued(&self, ctx: &dyn Calls) -> Result<(), Error> {
        self.stop_save(ctx)?;
        self.leave_later(ctx)?;
        if self.poll_history(ctx)? {
            return Ok(());
        }
        if self.wait_for_model(ctx)? {
            return Ok(());
        }
        if self.draining.get() {
            self.step(ctx)?;
            let drained = self.queue.borrow().is_empty()
                && self.history.borrow().is_none()
                && self.writing.borrow().is_none();
            self.draining.set(!drained);
            return Ok(());
        }
        while !self.work_over()
            && !self.window_changed.replace(false)
            && self.step(ctx)?
            && !self.run_paused(ctx)
        {}
        Ok(())
    }
}
