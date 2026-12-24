//! Marker discovery and window-owned closed state never alter Buffer bytes.

use alloc::collections::BTreeSet;
use alloc::vec::Vec;
use reovim_client_api::folds::Closed;
use reovim_kernel_interface::{Error, Rd};

use crate::{Effect, Vim};

mod anew;
mod carry;
mod commands;
mod drawn;
mod indent;
mod progress;
mod reached;
mod supplied;
mod syntax;
pub use carry::{Carried, Moved};
pub use progress::{FoldStep, LEFT_OUT};

const MAX_BYTES: usize = 16 * 1024 * 1024;
const MAX_FOLDS: usize = 4096;
const NOT_UTF8: &str = "E: this text is not UTF-8 and is not folded";

#[derive(Clone, Debug, PartialEq)]
struct Candidate {
    range: Closed,
    marker: usize,
    depth: usize,
}

#[derive(Clone, Debug, Default)]
pub struct State {
    pub generation: u64,
    closed: Vec<Candidate>,
    candidates: Vec<Candidate>,
    prepared: bool,
    fault: Option<Error>,
    index: Option<indent::Index>,
    work: Option<indent::Work>,
    resume: progress::Resume,
    reported: bool,
    syntax: Option<syntax::Source>,
    /// The lines nobody saw when an edit asked for a scan, kept for the
    /// next edit of its undo step. A fold command begins anew.
    unseen: Option<anew::Unseen>,
    /// A move that opens folds ended before this work did.
    reveal: bool,
}

impl State {
    pub fn has_closed(&self) -> bool {
        !self.shown().is_empty()
    }

    /// The closed folds a window shows: none once a scan was refused,
    /// for a text without its folds is still a text to read and edit.
    fn shown(&self) -> &[Candidate] {
        if self.fault.is_some() { &[] } else { &self.closed }
    }

    pub fn covering(&self, at: usize) -> Option<&Closed> {
        self.shown()
            .iter()
            .find(|v| v.range.from <= at as u64 && (at as u64) < v.range.to)
            .map(|v| &v.range)
    }

    pub(super) fn prepare(
        &mut self,
        text: &str,
        options: &reovim_client_api::chrome::view_options::Values,
    ) {
        if self.prepared {
            return;
        }
        self.prepared = true;
        if options.foldmethod == "syntax" {
            self.start_syntax(text);
            self.bump();
            return;
        }
        if options.foldmethod == "indent" {
            self.start_indent(text, options, None);
            self.bump();
            return;
        }
        match markers(text) {
            Ok(candidates) => {
                self.closed = candidates
                    .iter()
                    .filter(|v| v.depth as u64 > options.foldlevel)
                    .cloned()
                    .collect();
                self.candidates = candidates;
            }
            Err(error) => self.fault = Some(error),
        }
        self.bump();
    }

    const fn bump(&mut self) -> bool {
        let Some(next) = self.generation.checked_add(1) else {
            self.fault = Some(Error::NoSpace);
            return false;
        };
        self.generation = next;
        true
    }

    pub fn restore(&mut self, state: Self) {
        self.generation = self.generation.max(state.generation);
        self.closed = state.closed;
        self.candidates = state.candidates;
        self.prepared = state.prepared;
        self.fault = state.fault;
        self.index = state.index;
        self.work = state.work;
        self.resume = state.resume;
        self.reported = state.reported;
        self.syntax = state.syntax;
        self.unseen = state.unseen;
        self.bump();
    }

    /// The edits of one change, already made: `text` and its `lines`
    /// are what they left.
    pub fn edited(
        &mut self,
        text: &str,
        edits: &Carried<'_>,
        lines: (&[usize], usize),
        options: &reovim_client_api::chrome::view_options::Values,
    ) {
        if !self.bump() {
            return;
        }
        self.look_away(edits);
        match options.foldmethod.as_str() {
            "syntax" => self.start_syntax(text),
            // Several edits leave no single place to scan again.
            "indent" => self.start_indent(text, options, edits.only()),
            _ => return self.marked_anew(text, edits, options),
        }
        self.closed.retain_mut(|v| carry::lines(v, edits, lines));
        self.candidates.retain_mut(|v| carry::lines(v, edits, lines));
    }

    /// Markers are found again at once.
    fn marked_anew(
        &mut self,
        text: &str,
        edits: &Carried<'_>,
        options: &reovim_client_api::chrome::view_options::Values,
    ) {
        let candidates = match markers(text) {
            Ok(candidates) => candidates,
            Err(error) => {
                self.closed.clear();
                self.fault = Some(error);
                return;
            }
        };
        let carried = |old: &[Candidate]| -> BTreeSet<_> {
            let marker = |v: &Candidate| edits.marker(v.marker);
            old.iter().map(|v| (marker(v), v.depth)).collect()
        };
        let (closed, known) =
            (carried(&self.closed), carried(&self.candidates));
        // A marker is its fold, however deep an edit above has put it. One
        // with a number can begin folds of several depths.
        let place = |new: &Candidate| (Some(new.marker), new.depth);
        let one = |old: &BTreeSet<_>, new: &Candidate| {
            let marker = Some(new.marker);
            old.range((marker, 0)..=(marker, MAX_FOLDS)).next().is_some()
        };
        self.closed = anew::closed(
            &candidates,
            (options.foldlevel, self.unseen.as_ref()),
            |new| {
                closed.contains(&place(new))
                    || one(&closed, new) && !known.contains(&place(new))
            },
            |new| one(&known, new),
        );
        self.candidates = candidates;
        self.prepared = true;
        self.fault = None;
    }

    /// Opens or closes `count` folds at each line of `from..=to`, or all
    /// of them with none. With a count the lines of a closed fold are
    /// one. Whether there is a fold at any.
    fn change(
        &mut self,
        (from, to): (usize, usize),
        close: bool,
        count: Option<usize>,
    ) -> Result<bool, Error> {
        if self.generation == u64::MAX {
            return Err(Error::NoSpace);
        }
        if self.pending() {
            return Err(Error::Busy);
        }
        if let Some(error) = self.fault {
            return Err(error);
        }
        self.unseen = None;
        let candidates = self.candidates.clone();
        let before = self.closed.clone();
        if count.is_none() {
            self.change_all(&candidates, (from as u64, to as u64), close);
        }
        let mut next = count.is_some().then_some(from);
        while let Some(at) = next.filter(|at| *at <= to) {
            let below = self.below(at);
            let _ = (0..count.unwrap_or(0).min(MAX_FOLDS))
                .take_while(|_| self.change_one(&candidates, at, close))
                .count();
            // Nothing changes above the next fold's first line.
            let starts = candidates.iter().map(|v| v.range.from);
            next = below
                .max(self.below(at))
                .or_else(|| starts.filter(|v| *v > at as u64).min())
                .map(crate::counted);
        }
        self.closed
            .sort_by_key(|v| (v.range.from, core::cmp::Reverse(v.range.to)));
        self.fault = None;
        if before != self.closed {
            self.bump();
        }
        let (from, to) = (from as u64, to as u64);
        Ok(candidates.iter().any(|v| v.range.from <= to && from < v.range.to))
    }

    /// Closes every fold at `from..=to`, or opens each closed one there
    /// and what is closed in it.
    fn change_all(
        &mut self,
        candidates: &[Candidate],
        (from, to): (u64, u64),
        close: bool,
    ) {
        let here = |v: &&Candidate| v.range.from <= to && from < v.range.to;
        if close {
            let open = |v: &&Candidate| !self.closed.contains(v);
            let more: Vec<_> =
                candidates.iter().filter(here).filter(open).cloned().collect();
            self.closed.extend(more);
            return;
        }
        let opened: Vec<_> =
            self.closed.iter().filter(here).map(|v| v.range.clone()).collect();
        self.closed.retain(|v| {
            let (from, to) = (v.range.from, v.range.to);
            !opened.iter().any(|v| v.from <= from && to <= v.to)
        });
    }

    /// The first byte below the closed fold `at` is in.
    fn below(&self, at: usize) -> Option<u64> {
        let folds = self.closed.iter().map(|v| &v.range);
        folds
            .filter(|v| v.from <= at as u64 && (at as u64) < v.to)
            .map(|v| v.to)
            .max()
    }

    fn change_one(
        &mut self,
        candidates: &[Candidate],
        at: usize,
        close: bool,
    ) -> bool {
        let Some(candidate) = self.target(candidates, at, close) else {
            return false;
        };
        if close {
            self.closed.push(candidate);
        } else {
            self.closed.retain(|v| v != &candidate);
        }
        true
    }

    fn covered(&self, candidate: &Candidate) -> bool {
        self.closed.iter().any(|old| {
            old.range.from <= candidate.range.from
                && old.range.to >= candidate.range.to
        })
    }

    fn target(
        &self,
        candidates: &[Candidate],
        at: usize,
        close: bool,
    ) -> Option<Candidate> {
        let contains = |v: &&Candidate| {
            v.range.from <= at as u64 && (at as u64) < v.range.to
        };
        if !close {
            return self
                .closed
                .iter()
                .filter(contains)
                .max_by_key(|v| v.range.to - v.range.from)
                .cloned();
        }
        candidates
            .iter()
            .filter(contains)
            .filter(|v| !self.closed.contains(v))
            .filter(|v| !self.covered(v))
            .min_by_key(|v| v.range.to - v.range.from)
            .cloned()
    }
}

impl Vim {
    /// Retained closed intervals for one window, without parsing or focus.
    /// None where the text was too large for folds, or its scan failed.
    ///
    /// ```
    /// use reovim_kernel_interface::Rd;
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.bind_window(Rd(1)).unwrap();
    /// assert!(vim.window_folds(Rd(1)).unwrap().1.is_empty());
    /// ```
    ///
    /// # Errors
    /// Gone for an unknown window; `NoSpace` at generation exhaustion.
    pub fn window_folds(
        &self,
        window: Rd,
    ) -> Result<(u64, Vec<Closed>), Error> {
        let state = if self.window_id == Some(window) {
            &self.window
        } else {
            self.windows.get(&window).ok_or(Error::Gone)?
        };
        if self.retained_buffer(state)?.paging.is_some() {
            return Err(Error::Unsupported);
        }
        if state.folds.generation == u64::MAX {
            return Err(Error::NoSpace);
        }
        if state.folds.pending()
            && !state.folds.proven_open(state.view_options.foldlevel)
        {
            return Err(Error::Busy);
        }
        Ok((
            state.folds.generation,
            state.folds.shown().iter().map(|v| v.range.clone()).collect(),
        ))
    }

    pub(super) fn fold_refused(&mut self, error: Error) -> Effect {
        let message = match error {
            Error::Busy => "E: fold source is preparing",
            Error::NoSpace
                if self.window.view_options.foldmethod == "indent" =>
            {
                "E: indent fold limit exceeded"
            }
            error if self.window.view_options.foldmethod == "syntax" => {
                syntax::refusal(error)
            }
            Error::NoSpace => "E: marker fold limit exceeded",
            _ => "E: fold source failed",
        };
        self.error(message)
    }

    pub(crate) fn fold_command(
        &mut self,
        lines: (usize, usize),
        close: bool,
        count: Option<usize>,
    ) -> Effect {
        if self.buffer_state.raw.is_some() {
            return self.error(NOT_UTF8);
        }
        self.window
            .folds
            .prepare(&self.buffer_state.text, &self.window.view_options);
        match self.window.folds.change(lines, close, count) {
            Ok(true) => {
                self.window.row_top = None;
                self.row_want = None;
                Effect::Moved
            }
            Ok(false) => self.error("E490: No fold found"),
            Err(error) => self.fold_refused(error),
        }
    }
}

#[derive(Clone, Copy)]
struct Start {
    from: usize,
    line: usize,
    marker: usize,
}

fn markers(text: &str) -> Result<Vec<Candidate>, Error> {
    if text.len() > MAX_BYTES {
        return Err(Error::NoSpace);
    }
    // Each edit of a block scans the text again, most often for
    // nothing: a plain search for both markers finds that out far
    // sooner. A numbered `}}}` makes folds of its own.
    if !text.contains("{{{") && !text.contains("}}}") {
        return Ok(Vec::new());
    }
    let mut stack = Vec::new();
    let mut result = Vec::new();
    let mut from = 0;
    let mut lines = 0;
    for (line, source) in text.split_inclusive('\n').enumerate() {
        walk_line(
            source,
            Start { from, line, marker: from },
            &mut stack,
            &mut result,
        )?;
        from += source.len();
        lines = line + 1;
    }
    finish(&mut stack, &mut result, 0, text.len(), lines)?;
    result.sort_by_key(|v| (v.range.from, core::cmp::Reverse(v.range.to)));
    result.dedup_by(|a, b| a.range == b.range);
    Ok(result)
}

fn walk_line(
    source: &str,
    start: Start,
    stack: &mut Vec<Start>,
    out: &mut Vec<Candidate>,
) -> Result<(), Error> {
    let mut offset = 0;
    while offset + 3 <= source.len() {
        let rest = &source.as_bytes()[offset..];
        if !rest.starts_with(b"{{{") && !rest.starts_with(b"}}}") {
            offset += 1;
            continue;
        }
        let close = rest.starts_with(b"}}}");
        let (digits, number) = level(&rest[3..])?;
        marker(
            stack,
            out,
            Start { marker: start.from + offset, ..start },
            source.len(),
            close,
            number,
        )?;
        offset += 3 + digits;
    }
    Ok(())
}

fn level(bytes: &[u8]) -> Result<(usize, Option<usize>), Error> {
    let mut value = 0usize;
    let mut digits = 0;
    for &byte in bytes.iter().take_while(|b| b.is_ascii_digit()) {
        value = value
            .checked_mul(10)
            .and_then(|v| v.checked_add(usize::from(byte - b'0')))
            .ok_or(Error::NoSpace)?;
        if value > MAX_FOLDS {
            return Err(Error::NoSpace);
        }
        digits += 1;
    }
    Ok((digits, (digits > 0).then_some(value)))
}

fn marker(
    stack: &mut Vec<Start>,
    out: &mut Vec<Candidate>,
    start: Start,
    length: usize,
    close: bool,
    number: Option<usize>,
) -> Result<(), Error> {
    if number == Some(0) {
        return Ok(());
    }
    if close {
        let remaining =
            number.map_or_else(|| stack.len().saturating_sub(1), |n| n - 1);
        while stack.len() < remaining {
            stack.push(start);
        }
        return finish(
            stack,
            out,
            remaining,
            start.from + length,
            start.line + 1,
        );
    }
    if let Some(number) = number {
        finish(stack, out, number - 1, start.from, start.line)?;
        while stack.len() < number - 1 {
            stack.push(start);
        }
    }
    if stack.len() >= MAX_FOLDS {
        return Err(Error::NoSpace);
    }
    stack.push(start);
    Ok(())
}

fn finish(
    stack: &mut Vec<Start>,
    out: &mut Vec<Candidate>,
    remaining: usize,
    to: usize,
    line: usize,
) -> Result<(), Error> {
    while stack.len() > remaining {
        let start = stack.pop().expect("nonempty fold stack");
        if line.saturating_sub(start.line) < 2 {
            continue;
        }
        if out.len() >= MAX_FOLDS {
            return Err(Error::NoSpace);
        }
        out.push(Candidate {
            marker: start.marker,
            depth: stack.len() + 1,
            range: Closed {
                from: start.from as u64,
                to: to as u64,
                line: start.line as u64,
                lines: (line - start.line) as u64,
            },
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_exhausted_generation_never_republishes_a_changed_snapshot() {
        let mut state = State { generation: u64::MAX, ..State::default() };
        let edit = crate::edited(0, 0, "x".into(), false);
        state.edited(
            "x",
            &Carried::new(alloc::vec![Moved::new(&edit, (&[0], 0))]),
            (&[0], 1),
            &reovim_client_api::chrome::view_options::Values::default(),
        );
        assert_eq!(state.fault, Some(Error::NoSpace));
        assert_eq!(state.change((0, 0), true, Some(1)), Err(Error::NoSpace));
        assert_eq!(state.generation, u64::MAX);
        assert_eq!(state.fault, Some(Error::NoSpace));
        let mut vim = Vim::default();
        vim.bind_window(Rd(1)).unwrap();
        vim.window.folds = state;
        assert_eq!(vim.window_folds(Rd(1)), Err(Error::NoSpace));
    }
}
