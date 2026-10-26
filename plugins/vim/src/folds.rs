//! Marker discovery and window-owned closed state never alter Buffer bytes.

use alloc::vec::Vec;
use reovim_client_api::folds::Closed;
use reovim_kernel_interface::{Error, Rd};

use crate::{Edit, Effect, Vim, counted};

mod commands;

const MAX_BYTES: usize = 16 * 1024 * 1024;
const MAX_FOLDS: usize = 4096;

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
}

impl State {
    pub const fn has_closed(&self) -> bool {
        !self.closed.is_empty()
    }

    pub fn covering(&self, at: usize) -> Option<&Closed> {
        self.closed
            .iter()
            .find(|v| v.range.from <= at as u64 && (at as u64) < v.range.to)
            .map(|v| &v.range)
    }

    pub(super) fn prepare(&mut self, text: &str, level: u64) {
        if self.prepared {
            return;
        }
        self.prepared = true;
        match markers(text) {
            Ok(candidates) => {
                self.closed = candidates
                    .iter()
                    .filter(|v| v.depth as u64 > level)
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
        self.bump();
    }

    pub fn edited(&mut self, text: &str, edit: &Edit, level: u64) {
        if !self.bump() {
            return;
        }
        let candidates = match markers(text) {
            Ok(candidates) => candidates,
            Err(error) => {
                self.closed.clear();
                self.fault = Some(error);
                return;
            }
        };
        self.closed = candidates
            .iter()
            .filter(|new| self.retained(new, edit, level))
            .cloned()
            .collect();
        self.candidates = candidates;
        self.prepared = true;
        self.fault = None;
    }

    fn retained(&self, new: &Candidate, edit: &Edit, level: u64) -> bool {
        self.closed.iter().any(|old| follows(old, new, edit))
            || new.depth as u64 > level
                && !self.candidates.iter().any(|old| follows(old, new, edit))
    }

    fn change(
        &mut self,
        text: &str,
        at: usize,
        close: bool,
        count: usize,
    ) -> Result<bool, Error> {
        if self.generation == u64::MAX {
            return Err(Error::NoSpace);
        }
        self.prepare(text, 99);
        if let Some(error) = self.fault {
            return Err(error);
        }
        let candidates = self.candidates.clone();
        let before = self.closed.clone();
        let mut remaining = count.min(MAX_FOLDS);
        while remaining > 0 && self.change_one(&candidates, at, close) {
            remaining -= 1;
        }
        self.closed
            .sort_by_key(|v| (v.range.from, core::cmp::Reverse(v.range.to)));
        self.fault = None;
        let changed = before != self.closed;
        if changed {
            self.bump();
        }
        Ok(changed)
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
    ///
    /// ```
    /// use reovim_kernel_interface::Rd;
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.bind_window(Rd(1)).unwrap();
    /// assert!(vim.window_folds(Rd(1)).unwrap().1.is_empty());
    /// ```
    ///
    /// # Errors
    /// Gone for an unknown window; `NoSpace` after a bounded source overflow.
    pub fn window_folds(
        &self,
        window: Rd,
    ) -> Result<(u64, Vec<Closed>), Error> {
        let state = if self.window_id == Some(window) {
            &self.window
        } else {
            self.windows.get(&window).ok_or(Error::Gone)?
        };
        if let Some(error) = state.folds.fault {
            return Err(error);
        }
        Ok((
            state.folds.generation,
            state.folds.closed.iter().map(|v| v.range.clone()).collect(),
        ))
    }

    pub(crate) fn fold_command(&mut self, close: bool, count: usize) -> Effect {
        if self.buffer_state.lossy {
            return self.error("E: this text is not UTF-8 and is not folded");
        }
        match self.window.folds.change(
            &self.buffer_state.text,
            self.window.cursor,
            close,
            count,
        ) {
            Ok(true) => {
                self.window.row_top = None;
                self.row_want = None;
                Effect::Moved
            }
            Ok(false) => self.error("E490: No fold found"),
            Err(Error::NoSpace) => self.error("E: marker fold limit exceeded"),
            Err(_) => self.error("E: marker fold failed"),
        }
    }
}

fn follows(old: &Candidate, new: &Candidate, edit: &Edit) -> bool {
    shifted(old.marker, edit) == Some(new.marker) && old.depth == new.depth
}

fn shifted(at: usize, edit: &Edit) -> Option<usize> {
    let from = counted(edit.at);
    let to = from.saturating_add(counted(edit.len));
    if from <= at && at < to {
        return None;
    }
    Some(if to <= at {
        at.saturating_sub(to - from).saturating_add(edit.text.len())
    } else {
        at
    })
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
        state.edited("x", &crate::edited(0, 0, "x".into(), false), 99);
        assert_eq!(state.fault, Some(Error::NoSpace));
        assert_eq!(
            state.change("head {{{\nend }}}\n", 0, true, 1),
            Err(Error::NoSpace)
        );
        assert_eq!(state.generation, u64::MAX);
        assert_eq!(state.fault, Some(Error::NoSpace));
    }
}
