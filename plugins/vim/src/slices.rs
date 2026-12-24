//! Work over many lines that goes on from frame to frame: a `:s`, and
//! the choice of the lines of a `:g`. A `:g` command by command and the
//! keys of a macro only pause here; the host has what is left of them.
//!
//! The text stays as it is until the end, where all that was done is one
//! change. Any other change to the text, and another Buffer or window
//! coming to the front, ends the work with nothing done.

mod crossing;

use alloc::collections::VecDeque;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use reovim_client_api::resolver::State;
use reovim_pattern::{Pattern, Spent};

use crate::bins::canonical;
use crate::global::Global;
use crate::{Edit, Effect, Mode, Vim, counted, ex_parts};

pub use crossing::{Crossing, substituted};

/// The work in hand, under the number its wait has.
#[derive(Debug)]
pub struct Job {
    pub epoch: u64,
    work: Work,
    /// The matcher never found out about a line, which ends the work.
    spent: bool,
    /// A key of a macro began it, whose changes are one.
    fed: bool,
}

#[derive(Debug)]
enum Work {
    Choose(Choice),
    Change(Substitution),
    Paused(Pause),
}

/// What gave the frame back with more of it to do.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Pause {
    /// The marked lines of a `:g`.
    Lines,
    /// The keys of a macro or of a repeat.
    Keys,
}

/// A `:g` choosing its lines.
#[derive(Debug)]
pub struct Choice {
    pub pattern: Pattern,
    pub source: String,
    pub command: String,
    pub invert: bool,
    /// The first line not looked at yet, and the last there is to look
    /// at.
    pub range: (usize, usize),
    pub first: usize,
    pub lines: VecDeque<usize>,
    /// [`Vim::ended_text`]'s.
    pub ended: Option<String>,
}

/// A `:s` building its edits.
#[derive(Debug)]
pub struct Substitution {
    pub pattern: Pattern,
    pub source: String,
    pub replacement: String,
    pub all: bool,
    pub over: Vec<usize>,
    /// How many of `over` are done.
    pub done: usize,
    pub edits: Vec<Edit>,
    /// Where the pattern can take a line break.
    pub crossing: Option<Crossing>,
}

impl Choice {
    /// Look at the next line.
    fn line(&mut self, vim: &Vim) -> Result<(), Spent> {
        let line = self.range.0;
        let ended = self.ended.as_deref();
        let found = vim.begins_on(line, &self.pattern, ended)?;
        let chosen = found != self.invert;
        self.lines.extend(chosen.then_some(line));
        self.range.0 += 1;
        Ok(())
    }
}

impl Substitution {
    /// The next line's edit, if it has a match.
    fn line(&mut self, vim: &Vim) -> Result<(), Spent> {
        if self.crossing.is_some() {
            return self.crossed(vim);
        }
        let (start, end) = vim.buffer_state.marks.span(self.over[self.done]);
        let old = &vim.buffer_state.text[start..end];
        let new = substituted(old, &self.pattern, &self.replacement, self.all)?;
        self.edits.extend(new.map(|new| vim.rebuilt(start, end, new)));
        self.done += 1;
        Ok(())
    }

    fn crossed(&mut self, vim: &Vim) -> Result<(), Spent> {
        let Some(mut crossing) = self.crossing.take() else { return Ok(()) };
        let done = self.cross(&mut crossing, vim);
        self.crossing = Some(crossing);
        done
    }
}

impl Job {
    const fn over(&self) -> bool {
        self.spent
            || match &self.work {
                Work::Choose(choice) => choice.range.0 > choice.range.1,
                Work::Change(change) => change.done == change.over.len(),
                Work::Paused(_) => true,
            }
    }

    fn line(&mut self, vim: &Vim) {
        let done = match &mut self.work {
            Work::Choose(choice) => choice.line(vim),
            Work::Change(change) => change.line(vim),
            Work::Paused(_) => Ok(()),
        };
        self.spent = done.is_err();
    }
}

impl Vim {
    pub(crate) fn begin_choice(&mut self, choice: Choice) {
        self.hold_work(Work::Choose(choice));
    }

    pub(crate) fn begin_substitution(&mut self, substitution: Substitution) {
        self.hold_work(Work::Change(substitution));
    }

    fn hold_work(&mut self, work: Work) {
        let epoch = self.continuing();
        self.job =
            Some(Job { epoch, work, spent: false, fed: self.macros.fed });
    }

    /// Give the frame back with the rest of a run to go on with.
    pub fn pause(&mut self, pause: Pause) {
        self.hold_work(Work::Paused(pause));
    }

    /// Whether work waits for the next frame to go on.
    #[must_use]
    pub const fn working(&self) -> bool {
        self.job.is_some()
    }

    /// Whether a `:s` is what waits, or its last line is done.
    #[must_use]
    pub fn substituting(&self) -> bool {
        self.job.as_ref().is_some_and(|j| matches!(j.work, Work::Change(_)))
    }

    /// Go on with the work in hand until `more`, asked after each line,
    /// says no. Whether every line is done: [`Self::substituted`] or
    /// [`Self::chosen`] ends it then.
    pub fn work(&mut self, more: &mut dyn FnMut() -> bool) -> bool {
        let Some(mut job) = self.job.take() else { return true };
        let mut time = true;
        while time && !job.over() {
            job.line(self);
            time = more();
        }
        let done = job.over();
        self.macros.fed |= done && job.fed;
        self.job = Some(job);
        done
    }

    /// The run that paused, which goes on now.
    pub fn resume(&mut self) -> Option<Pause> {
        let pause = |job: &mut Job| match job.work {
            Work::Paused(pause) => Some(pause),
            _ => None,
        };
        let job = self.job.take_if(|job| pause(job).is_some());
        job.and_then(|mut job| pause(&mut job))
    }

    /// The end of a `:g`'s choice: its lines are marked, or a message
    /// says why there are none.
    pub fn chosen(&mut self) -> bool {
        let Some(Job { work: Work::Choose(choice), spent, .. }) =
            self.job.take()
        else {
            return false;
        };
        if spent {
            self.too_costly();
            return false;
        }
        if choice.lines.is_empty() {
            let words = ["not found", "found in every line"];
            let word = words[usize::from(choice.invert)];
            self.noted(4, format!("Pattern {word}: {}", choice.source));
            return false;
        }
        self.undo_to_typed();
        let undone = &mut self.buffer_state.undone;
        let from = (undone.saved.take(), undone.want);
        let (address, name, ..) = ex_parts(&choice.command);
        let alone = matches!(canonical(name), "substitute" | "delete");
        self.global = Global {
            whole: alone && address.is_empty(),
            lines: choice.lines,
            command: choice.command,
            busy: true,
            from,
            gone: None,
        };
        self.set_previous();
        true
    }

    /// The end of a `:s`: its edits as one, or a message when there are
    /// none.
    pub fn substituted(&mut self) -> Effect {
        let Some(Job { work: Work::Change(ended), spent, .. }) =
            self.job.take()
        else {
            return Effect::Nothing;
        };
        if spent {
            return self.too_costly();
        }
        if self.fixed {
            return self.nothing_changed();
        }
        let joins = ended.crossing.as_ref().is_some_and(|on| on.joins);
        let none = ended.edits.is_empty() && !self.global.busy;
        if none && joins {
            // As nvim: the last line has none to join, and no fault.
            let column = self.position().1;
            let start = self.line_at(ended.over[0]).unwrap_or(0);
            self.window.cursor = self.at_column(start, column);
            return Effect::Moved;
        }
        if none {
            return self.missing(&ended.source);
        }
        self.lines_replaced(ended)
    }

    /// The work stopped by hand: what a `:s` did so far, as one change.
    pub fn stopped(&mut self) -> Effect {
        let ended = self.job.take();
        let effect = match ended {
            Some(Job { work: Work::Change(mut ended), fed, .. }) => {
                self.macros.fed |= fed;
                ended.cut(self);
                self.lines_replaced(ended)
            }
            _ => Effect::Nothing,
        };
        self.unpicked();
        effect
    }

    fn lines_replaced(&mut self, ended: Substitution) -> Effect {
        let line = ended.over[..ended.done].last();
        let last = line.map(|&line| self.buffer_state.marks.span(line));
        let last = last.filter(|_| self.global.whole);
        if ended.edits.is_empty() {
            self.window.cursor = last.map_or(self.window.cursor, |at| at.0);
            return Effect::Nothing;
        }
        let last = last.map(|at| at.1);
        let Some(on) = ended.crossing else {
            return self.replace_lines(ended.edits, last, None);
        };
        // The last break joined, the ones above it gone, a byte each.
        let below = on.breaks.last().map_or(0, |last| last.to);
        let seam = ended.edits.last().filter(|_| on.joins);
        let seam = seam.filter(|_| line.is_some_and(|&line| line < below));
        let seam = seam.map(|edit| counted(edit.at) + 1 - ended.edits.len());
        let last = last.max(Some(on.end));
        let effect = self.replace_lines(ended.edits, last, Some(on.breaks));
        if let Some(seam) = seam {
            self.window.cursor = seam;
            self.clamp();
            self.window.want = self.wanted();
        }
        effect
    }

    /// Whether the lines a `:g` marked are gone over.
    #[must_use]
    pub const fn marking(&self) -> bool {
        self.global.busy
    }

    /// Whether the mode is one that `<C-c>` ends.
    #[must_use]
    pub fn off_normal(&self) -> bool {
        self.mode != Mode::Normal
    }

    /// The text the work goes over is no longer the one in front.
    pub fn left_work(&mut self) {
        if self.job.take().is_some() {
            self.unpicked();
        }
    }

    /// Another text or window comes to the front, and nothing that the
    /// last one waited for is wanted.
    pub(crate) fn left_waits(&mut self) {
        self.row_wait = None;
        self.row_answer = None;
        self.row_want = None;
        self.tree_wait = None;
        self.tree_selected = None;
        self.left_work();
    }

    /// How far the work in hand has come, for the row.
    pub(crate) fn work_word(&self) -> String {
        let share = |done: usize, all: usize| {
            let tenths = done as u128 * 1000 / all.max(1) as u128;
            format!("{}.{}%", tenths / 10, tenths % 10)
        };
        match self.job.as_ref().map(|job| &job.work) {
            Some(Work::Choose(choice)) => {
                let (next, last) = choice.range;
                let all = last + 1 - choice.first;
                format!(":g  {}", share(next - choice.first, all))
            }
            Some(Work::Change(change)) => {
                format!(":s  {}", share(change.done, change.over.len()))
            }
            Some(Work::Paused(Pause::Lines)) => {
                format!(":g  {} lines left", self.global.lines.len())
            }
            Some(Work::Paused(Pause::Keys)) | None => String::new(),
        }
    }

    /// The one record a frame reads of the resolver: the mode, what a
    /// command has typed so far, and the continuation an outcome
    /// waits on. Read once beside [`Vim::view`]; the host reads no
    /// field beside it, the row's own word being in the `View` the
    /// same read answers.
    #[must_use]
    pub fn state(&self) -> State {
        State {
            mode: self.mode.code(),
            showcmd: self.showcmd(),
            waiting: self.waited_on(),
        }
    }

    /// The continuation an outcome is waiting to be answered on: the
    /// work in hand, a search's own list while a motion waits on it,
    /// else the put waiting for the clipboard, and 0 where nothing
    /// waits.
    const fn waited_on(&self) -> u64 {
        if let Some(job) = &self.job {
            job.epoch
        } else if let Some(waiting) = &self.row_wait {
            waiting.request.epoch
        } else if let Some(waiting) = &self.tree_wait {
            waiting.epoch()
        } else if self.waiting() {
            self.found.epoch
        } else if let Some(put) = self.put {
            put.continuation
        } else {
            0
        }
    }
}
