//! Edits one command makes on many lines, read as one: what `:s` over
//! a range and a block's change send and move the kept places by.

use alloc::string::String;
use alloc::vec::Vec;

use crate::{Edit, Vim, counted, edited};

/// What moves the places a person left: one edit, or a batch of them.
#[derive(Debug)]
pub enum Moves<'a> {
    One(&'a Edit),
    Lines(Lines),
}

/// Edits made from the bottom up, each inside one line, as one map of
/// lines. Moving every place past each edit in turn reads
/// the whole text again for every line changed.
#[derive(Debug)]
pub struct Lines {
    whole: Edit,
    /// From which old line on how many lines the edits put above it.
    breaks: Vec<(usize, usize)>,
}

impl Moves<'_> {
    /// The one edit, or the one from the first changed byte to the last.
    pub const fn whole(&self) -> &Edit {
        match self {
            Self::One(edit) => edit,
            Self::Lines(lines) => &lines.whole,
        }
    }
}

impl Lines {
    /// The line old line `line` now is.
    pub fn line(&self, line: usize) -> usize {
        let past = self.breaks.partition_point(|&(from, _)| from <= line);
        line + past.checked_sub(1).map_or(0, |last| self.breaks[last].1)
    }
}

/// `edits` over lines that began at `starts`, `whole` being all of
/// them; `None` where one of them took a line break.
pub fn lines(edits: &[Edit], whole: Edit, starts: &[usize]) -> Option<Lines> {
    let (mut breaks, mut above) = (Vec::new(), 0);
    for edit in edits.iter().rev() {
        let (at, len) = (counted(edit.at), counted(edit.len));
        let line = starts.partition_point(|&start| start <= at) - 1;
        if starts.get(line + 1).is_some_and(|&next| next <= at + len) {
            return None;
        }
        let lines = edit.text.matches('\n').count();
        above += lines;
        // An insert at a line's own start pushes that line too.
        let pushed = len == 0 && starts[line] == at;
        if lines > 0 {
            breaks.push((line + usize::from(!pushed), above));
        }
    }
    Some(Lines { whole, breaks })
}

/// `edits`, top to bottom and apart, over `text` in one pass: where the
/// first begins, how many bytes to the end of the last, and the text
/// that takes their place.
pub fn spliced(text: &str, edits: &[Edit]) -> (usize, usize, String) {
    let from = edits.first().map_or(0, |edit| counted(edit.at));
    let mut new = String::new();
    let mut at = from;
    for edit in edits {
        new.push_str(&text[at..counted(edit.at)]);
        new.push_str(&edit.text);
        at = counted(edit.at + edit.len);
    }
    (from, at - from, new)
}

/// The narrowest [`Edit`], `at` added to its own start, that turns
/// `old` into `new`: the bytes common at both ends left alone, chars
/// never split. `substitute` rebuilds a whole line to find what
/// changed in it; a mark past the changed bytes must keep its column,
/// which only holds when the edit `moved` and `batch_span` read is
/// this narrow, not the whole line.
pub fn minimal_edit(at: usize, old: &str, new: &str, join: bool) -> Edit {
    let prefix: usize = old
        .chars()
        .zip(new.chars())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    let suffix: usize = old[prefix..]
        .chars()
        .rev()
        .zip(new[prefix..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    edited(
        at + prefix,
        old.len() - prefix - suffix,
        String::from(&new[prefix..new.len() - suffix]),
        join,
    )
}

impl Vim {
    /// A batch as one move of every kept place, read before any place
    /// moves; `None` for edits that move them one by one.
    pub(crate) fn lines_moved(&self, edits: &[Edit]) -> Option<Lines> {
        let starts = self.buffer_state.marks.lines().0;
        lines(edits, self.whole(edits)?, starts)
    }

    /// A batch of `edits` this Vim just made, as the one edit from the
    /// first changed byte to the last. `None` for a single edit, for
    /// edits that do not run from the bottom up or are not one
    /// revision, and over a page, where rows keep their own places.
    ///
    /// A host sends this one instead: a Buffer is copied once then and
    /// not once a line.
    ///
    /// ```
    /// use reovim_plugin_vim::{Effect, Vim, edited};
    /// let mut vim = Vim::default();
    /// vim.loaded(b"a\nb\na\n");
    /// let made = vim.ran(|vim| vim.substitute((0, 2), "a/xy/"));
    /// let Effect::Edits(edits) = made else { panic!() };
    /// assert_eq!(edits.len(), 2);
    /// let whole = edited(0, 5, "xy\nb\nxy".into(), false);
    /// assert_eq!(vim.whole(&edits), Some(whole));
    /// assert_eq!(vim.whole(&edits[..1]), None);
    /// let mut apart = edits;
    /// apart[1].join = false;
    /// assert_eq!(vim.whole(&apart), None);
    /// ```
    #[must_use]
    pub fn whole(&self, edits: &[Edit]) -> Option<Edit> {
        let [low, .., top] = edits else { return None };
        if !self.is_batch(edits) {
            return None;
        }
        let at = counted(top.at);
        let len = counted(low.at + low.len) - at;
        let put: usize = edits.iter().map(|edit| edit.text.len()).sum();
        let taken: usize = edits.iter().map(|edit| counted(edit.len)).sum();
        let text = &self.buffer_state.text[at..at + len + put - taken];
        Some(edited(at, len, String::from(text), low.join))
    }

    /// Whether `edits` run from the bottom up as one revision.
    pub(crate) fn is_batch(&self, edits: &[Edit]) -> bool {
        let apart = |pair: &[Edit]| {
            pair[1].join && pair[1].at + pair[1].len <= pair[0].at
        };
        edits.len() > 1 && !self.is_paged() && edits.windows(2).all(apart)
    }

    /// `text`, about to replace `at..at + len`, given the `\n` it
    /// owes: a final `\n` ends a line, so an edit that leaves a text
    /// which had none ending in one — `o` at that end, a `\r` of
    /// `:s` there, the last line's chars taken — has put the cursor
    /// on a line the text does not hold, and one `\n` more is that
    /// line, as nvim holds `["11", ""]`. The splices that can reach
    /// the end (`edit`, `:s`, a block's) pass here first.
    pub(crate) fn owed_eol(&self, at: usize, len: usize, text: &mut String) {
        let last = at + len == self.buffer_state.text.len()
            && !self.buffer_state.text.ends_with('\n');
        let tail = if text.is_empty() {
            &self.buffer_state.text[..at]
        } else {
            text.as_str()
        };
        let owed = last && tail.ends_with('\n');
        if owed {
            text.push('\n');
        }
    }
}
