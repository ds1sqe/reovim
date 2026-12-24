//! Waits: a search for its list, and long work that goes on for a slice
//! of each frame, so that the screen is drawn and `<C-c>` is read.

use core::cell::{Cell, RefCell};

use reovim_kernel_interface::{Calls, Error};
use reovim_plugin_vim::bins::canonical;
use reovim_plugin_vim::{Effect, Key, Pause, Vim, ex_parts, keyed};

use super::{Editor, Input, NONE, READS, String, TYPED, clock_now, ops};

/// The most lines between two looks at the clock. A look costs as much as
/// many plain lines, and one costly line may take longer than a slice.
const LOOK: u32 = 32;

/// How long work is shared out over frames, and what waits for its end:
/// while it runs only `<C-c>`, a signal and a resize act at once.
#[derive(Default)]
pub struct Slices {
    /// How long one slice is; without it nothing is cut into them.
    nanos: Cell<Option<u64>>,
    began: Cell<Option<u64>>,
    /// The line about to run may leave work to later frames.
    pub asked: Cell<bool>,
    /// The frame began with work under way.
    pub carried: Cell<bool>,
    /// Work ended and input that waited for it is for the next frame.
    pub rest: Cell<bool>,
    /// The last line that could, and whether a binding ran it.
    line: RefCell<(String, bool)>,
}

impl Editor {
    /// Let a long `:s`, `:g` or macro give the frame back after `nanos`
    /// and go on in the next one, so that the screen is drawn and
    /// `<C-c>` is read. Whoever drives the frames asks for it, and goes
    /// on with them while [`Self::waiting`]; without it each command ends
    /// in the frame it began in.
    ///
    /// ```
    /// let editor = reovim_plugin_vim_host::Editor::new();
    /// editor.slice_after(16_000_000);
    /// assert!(!editor.waiting());
    /// ```
    pub fn slice_after(&self, nanos: u64) {
        self.slices.nanos.set(Some(nanos));
    }

    pub(super) fn slice_begins(&self) {
        self.slices.began.set(None);
        self.slices.rest.set(false);
        let sliced = self.slices.nanos.get().is_some();
        let paused = self.vim.borrow().waiting() || self.saving_line();
        self.slices.carried.set(sliced && paused && self.at_work());
    }

    /// Whether long work is under way: a `:s` or `:g`, a line of a `:g`
    /// that is being saved, or the keys of a macro. Only `<C-c>`, a signal
    /// and a resize act before it is over; the Driver keeps the rest.
    ///
    /// ```
    /// let editor = reovim_plugin_vim_host::Editor::new();
    /// assert!(!editor.at_work());
    /// ```
    #[must_use]
    pub fn at_work(&self) -> bool {
        self.saving_line() || self.vim.borrow().working() || self.running_keys()
    }

    pub(super) fn saving_line(&self) -> bool {
        self.writing.borrow().as_ref().is_some_and(|write| write.global)
    }

    /// Whether work from an earlier frame has ended in this one. Input that
    /// came in meanwhile takes the next: it finds the text sent and the
    /// message shown, as input after a command does.
    pub(super) fn work_over(&self) -> bool {
        let over = self.slices.carried.get() && !self.at_work();
        self.slices.rest.set(over && !self.queue.borrow().is_empty());
        over
    }

    pub(super) fn keep_line(&self, line: &str, bound: bool) {
        if self.slices.asked.get() {
            self.slices.line.replace((line.into(), bound));
        }
    }

    /// Whether this frame's slice is over. The first question begins it.
    fn late(&self, ctx: &dyn Calls) -> bool {
        let Some(slice) = self.slices.nanos.get() else { return false };
        // Without a clock there is no slice to end.
        let Ok(now) = clock_now(ctx) else { return false };
        let began = self.slices.began.get().unwrap_or(now);
        self.slices.began.set(Some(began));
        now.saturating_sub(began) >= slice
    }

    /// Let `line` leave its work to later frames when it is `sliced` and
    /// a command that can. Nothing stands behind it that needs the work done:
    /// `:s` and `:g` take the rest of their line whole.
    pub(super) fn slicing(&self, line: &str, sliced: bool) {
        let name = canonical(ex_parts(line).1);
        let long = matches!(name, "substitute" | "global" | "vglobal");
        self.slices.asked.set(sliced && long);
    }

    /// Go on with the `:s` or the choice of a `:g`, to its last line or,
    /// `sliced`, to the end of the slice. Whether the last line is done.
    pub(super) fn work(&self, ctx: &dyn Calls, sliced: bool) -> bool {
        // Look after 1, 2, 4 … lines, and then after every 32nd.
        let (mut lines, mut next) = (0_u32, 1);
        self.vim.borrow_mut().work(&mut || {
            lines += 1;
            let look = sliced && lines == next;
            next += u32::from(look) * LOOK.min(lines);
            !(look && self.late(ctx))
        })
    }

    /// One turn of the work that waits. `false` ends the frame with the
    /// rest of it left.
    fn went_on(&self, ctx: &dyn Calls) -> Result<bool, Error> {
        let paused = self.vim.borrow_mut().resume();
        match paused {
            // A key at least, however short the slice is.
            Some(Pause::Keys) => return self.step(ctx),
            Some(Pause::Lines) => self.marked_lines(ctx)?,
            None if !self.work(ctx, true) => return Ok(false),
            None => self.work_ended(ctx)?,
        }
        self.vim.borrow_mut().unfed();
        self.tail();
        Ok(!self.vim.borrow().working())
    }

    fn work_ended(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let line = self.vim.borrow().substituting();
        if line {
            self.substitution_ended(ctx, Vim::substituted)?;
        }
        let mut vim = self.vim.borrow_mut();
        let marking = if line { vim.marking() } else { vim.chosen() };
        drop(vim);
        match (marking, line) {
            (true, _) => self.marked_lines(ctx),
            (false, true) => Ok(()),
            (false, false) => self.global_said(ctx),
        }
    }

    fn marked_lines(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let result = self.stale(ctx, None, |ctx| {
            self.global_lines(ctx, true)?;
            self.global_said(ctx)
        });
        self.finish_effect(ctx, "global", result)
    }

    /// What the lines of a `:g` said, shown as a whole one shows it, once
    /// none is left.
    fn global_said(&self, ctx: &dyn Calls) -> Result<(), Error> {
        if self.vim.borrow().marking() {
            return Ok(());
        }
        let (line, bound) = self.slices.line.borrow().clone();
        let said = self.vim.borrow_mut().saying();
        let failed = self.vim.borrow().ringing();
        self.command_output(ctx, &line, said, bound, failed)
    }

    /// `ending`'s edits sent, and its message said, as a line does that
    /// ends in its own frame.
    fn substitution_ended(
        &self,
        ctx: &dyn Calls,
        ending: fn(&mut Vim) -> Effect,
    ) -> Result<(), Error> {
        let mut said = String::new();
        let result = self.stale(ctx, None, |ctx| {
            said = self.did(ctx, ending)?;
            Ok(())
        });
        if said.is_empty() {
            return self.finish_effect(ctx, "substitute", result);
        }
        if self.vim.borrow_mut().rung() {
            self.fails_with(&said);
        } else {
            self.says(&said);
        }
        self.finish_effect(ctx, "substitute", result)
    }

    /// Whether keys are left of a run nobody typed.
    pub(super) fn running_keys(&self) -> bool {
        self.queue.borrow().iter().any(|input| input.origin != TYPED)
    }

    /// Whether the keys of a run have had their time in this frame. They
    /// wait for the next one then.
    pub(super) fn run_paused(&self, ctx: &dyn Calls) -> bool {
        let pauses = self.running_keys()
            && !self.vim.borrow().waiting()
            // The save goes on with its `:g`, and the keys after that.
            && !self.saving_line()
            && self.late(ctx);
        if pauses {
            self.vim.borrow_mut().pause(Pause::Keys);
        }
        pauses
    }

    /// Long work ended by the first `<C-c>` typed: what a `:s` did so far is
    /// one change, the lines a `:g` has left stay as they are, and the
    /// keys left of a run go, with the line and the mode they opened.
    fn cut_work(&self, ctx: &dyn Calls) -> Result<bool, Error> {
        // Before the key is taken, which ends the change of a macro.
        self.substitution_ended(ctx, Vim::stopped)?;
        let cut = self.ctrl_c();
        let key = cut.and_then(|cut| self.queue.borrow().get(cut).cloned());
        cut.map_or(Ok(()), |cut| self.interrupted_inputs(ctx, cut))?;
        self.vim.borrow_mut().interrupted();
        if let Some(key) = key.filter(|_| self.vim.borrow().off_normal()) {
            self.escaped(ctx, &keyed(Key::Esc, TYPED, &key.press))?;
        }
        self.vim.borrow_mut().unfed();
        self.tail();
        self.says("Interrupted");
        Ok(true)
    }

    /// `esc`, to the `:` line where one is open.
    fn escaped(&self, ctx: &dyn Calls, esc: &Input) -> Result<(), Error> {
        if self.routed(ctx, esc.clone())? {
            return self.perform_prompt(ctx);
        }
        let effect = self.key(esc.clone());
        self.performed(ctx, effect)
    }

    /// One turn of a frame while a search waits: the key that ends it,
    /// or one crank of its fill. `false` where the frame has spent its
    /// reads, which is what ends the frame and leaves the rest to the
    /// next one.
    pub(super) fn waited(&self, ctx: &dyn Calls) -> Result<bool, Error> {
        if let Some(cut) = self.interrupting() {
            return self.cut_wait(ctx, cut);
        }
        if self.vim.borrow().working() {
            return self.went_on(ctx);
        }
        if self.clipboard_read.borrow().is_some() {
            return Ok(false);
        }
        let row = self.vim.borrow().row_wants();
        if let Some(want) = row {
            return self.row_waited(ctx, &want);
        }
        let tree = self.vim.borrow().tree_wants();
        if tree.is_some() && self.stay()?.tree_busy.get() {
            return Ok(false);
        }
        if let Some(want) = tree {
            self.tree_read(ctx, &want)?;
            self.tail();
            return Ok(true);
        }
        if self.stay()?.reads.get() >= READS {
            return Ok(false);
        }
        let wanted = self.vim.borrow_mut().wants();
        let Some(want) = wanted else { return Ok(false) };
        let effect = self.sought(ctx, &want)?;
        self.performed(ctx, effect)?;
        self.tail();
        Ok(true)
    }

    pub(super) fn cut_wait(
        &self,
        ctx: &dyn Calls,
        cut: usize,
    ) -> Result<bool, Error> {
        if self.notebook_cut(ctx, cut)? {
            return Ok(false);
        }
        if self.vim.borrow().working() || self.running_keys() {
            return self.cut_work(ctx);
        }
        self.drop_wait(ctx, cut).map(|()| true)
    }

    pub(super) fn drop_wait(
        &self,
        ctx: &dyn Calls,
        cut: usize,
    ) -> Result<(), Error> {
        // Search cancellation drains through its key, preserving later input.
        self.interrupted_inputs(ctx, cut)?;
        if let Some((_, held)) = self.clipboard_read.borrow_mut().take() {
            ops::shut(ctx, &[held]);
        }
        self.vim.borrow_mut().interrupted();
        self.stay()?.searching.set(NONE);
        self.tail();
        Ok(())
    }

    /// Where the key that ends a wait stands in the queue: the first
    /// `<C-c>` anywhere in it, or an `<Esc>` that is its front key.
    ///
    /// An `<Esc>` behind another key belongs to that key, `ix<Esc>`
    /// typed while a search waits being an insert at the landing; a
    /// fed one is a key of its run and waits as any other does. Long work
    /// ends on `<C-c>` alone: an `<Esc>` typed after a `:s` is no wish to
    /// have half of it.
    pub(super) fn interrupting(&self) -> Option<usize> {
        let esc = || {
            let queue = self.queue.borrow();
            let first = queue.front().is_some_and(|i| was(i, Key::Esc));
            (first && !self.vim.borrow().working()).then_some(0)
        };
        self.ctrl_c().or_else(esc)
    }

    fn ctrl_c(&self) -> Option<usize> {
        let queue = self.queue.borrow();
        queue.iter().position(|input| was(input, Key::Ctrl('c')))
    }

    fn lines_paused(&self, ctx: &dyn Calls) -> bool {
        let late = self.late(ctx);
        if late {
            self.vim.borrow_mut().pause(Pause::Lines);
        }
        late
    }

    /// Retire a completed selection; a save job retains its remaining lines.
    /// One that is `sliced` gives the frame back when its time is over,
    /// and [`Self::went_on`] comes back here.
    pub(super) fn global_lines(
        &self,
        ctx: &dyn Calls,
        sliced: bool,
    ) -> Result<(), Error> {
        let mut result = self.global_step(ctx, sliced);
        while result == Ok(true)
            && !(self.save_awaited() || self.vim.borrow().working())
            && !(sliced && self.lines_paused(ctx))
        {
            result = self.global_step(ctx, sliced);
        }
        if self.vim.borrow().working() {
            return result.map(|_| ());
        }
        if result == Ok(true)
            && let Some(write) = self.writing.borrow_mut().as_mut()
        {
            write.global = true;
            return Ok(());
        }
        let result = result.map(|_| ());
        self.vim.borrow_mut().unpicked();
        if result.is_err() {
            self.reloaded(ctx)?;
        }
        result
    }

    /// No borrow is held while a line calls back through the tree. A
    /// line that rang, or asked the region away, is the run's last.
    fn global_step(
        &self,
        ctx: &dyn Calls,
        sliced: bool,
    ) -> Result<bool, Error> {
        let next = self.vim.borrow_mut().next_marked();
        let Some(effect) = next else { return Ok(false) };
        match effect {
            Effect::Command(command) => {
                self.slicing(&command.line, sliced);
                let result = self.ex_command(ctx, &command.line);
                self.slices.asked.set(false);
                result?;
            }
            effect => self.act(ctx, effect)?,
        }
        Ok(!self.vim.borrow().ringing() && !self.stay()?.asked.get())
    }
}

/// Whether `input` is `key`, typed by a person.
fn was(input: &Input, key: Key) -> bool {
    input.origin == TYPED && input.press.key == key.code()
}
