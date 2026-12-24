//! Edits one command makes on many lines, read as one: what `:s` over
//! a range, `:g` and a block's change send and move the kept places by.

use alloc::string::String;
use alloc::vec::Vec;

use crate::marks::{Pos, line_of};
use crate::{Edit, Vim, counted, edited};

/// What moves the places a person left: one edit, or a batch of them.
#[derive(Debug)]
pub enum Moves<'a> {
    One(&'a Edit),
    Lines(Lines),
}

/// Edits made from the bottom up, each inside one line or taking whole
/// ones, as one map of lines. Moving every place past each edit in turn
/// reads the whole text again for every line changed.
#[derive(Debug)]
pub struct Lines {
    whole: Edit,
    breaks: Vec<Break>,
}

/// Lines an edit took or put.
#[derive(Debug)]
pub struct Break {
    /// The old lines it took, `from == to` where it only put some.
    pub from: usize,
    pub to: usize,
    /// Where old line `to` now is, and the line that stands for one of
    /// those it took.
    pub now: usize,
    pub fallen: usize,
    /// Their text is on the line above them now, so a mark goes along.
    pub joins: bool,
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
    /// `breaks`, from the top down, of the edits that make `whole`.
    pub const fn new(whole: Edit, breaks: Vec<Break>) -> Self {
        Self { whole, breaks }
    }

    /// The line old line `line` now is; `Err` with the line in its place
    /// where an edit took it.
    pub fn line(&self, line: usize) -> Result<usize, usize> {
        let Some(last) = self.above(line) else { return Ok(line) };
        let &Break { to, now, fallen, .. } = last;
        if to <= line { Ok(now + line - to) } else { Err(fallen) }
    }

    /// The last break that begins on `line` or above it.
    fn above(&self, line: usize) -> Option<&Break> {
        let past = self.breaks.partition_point(|last| last.from <= line);
        self.breaks[..past].last()
    }

    /// Where `pos` is now; `None` where an edit took its line. `starts`
    /// are the old lines'.
    pub fn place(&self, pos: Pos, starts: &[usize]) -> Option<Pos> {
        let Pos { line, column } = pos;
        let Some(last) = self.above(line).filter(|last| line < last.to) else {
            return self.line(line).ok().map(|line| Pos { line, column });
        };
        if !last.joins {
            return None;
        }
        // The text above it on the joined line, without its newlines.
        let first = last.from - 1;
        let above = starts[line] - starts[first] - (line - first);
        Some(Pos { line: last.fallen, column: above + column })
    }
}

/// `edits` over `length` bytes whose lines began at `starts`, `whole`
/// being all of them; `None` where one of them joined two lines.
pub fn lines(
    edits: &[Edit],
    whole: Edit,
    (starts, length): (&[usize], usize),
) -> Option<Lines> {
    let (mut breaks, mut above, mut gone) = (Vec::new(), 0, 0);
    for edit in edits.iter().rev() {
        let (at, len) = (counted(edit.at), counted(edit.len));
        let line = line_of(starts, at);
        let lines = edit.text.matches('\n').count();
        if starts.get(line + 1).is_some_and(|&next| next <= at + len) {
            let (from, to) = whole_lines(starts, length, (at, at + len))?;
            let now = line + above - gone;
            breaks.push(Break { from, to, now, fallen: now, joins: false });
            gone += to - from;
        } else if lines > 0 {
            // An insert at a line's own start pushes that line too.
            let pushed = len == 0 && starts[line] == at;
            let from = line + usize::from(!pushed);
            let now = from + above + lines - gone;
            let to = from;
            breaks.push(Break { from, to, now, fallen: now, joins: false });
        }
        above += lines;
    }
    Some(Lines { whole, breaks })
}

/// The lines `at..end` takes whole. The last ones of a text without a
/// final break go with the break before them, so that what stood on them
/// is then on the line above.
fn whole_lines(
    starts: &[usize],
    length: usize,
    (at, end): (usize, usize),
) -> Option<(usize, usize)> {
    let (first, last) = (line_of(starts, at), line_of(starts, end));
    if starts[first] == at && starts[last] == end {
        return Some((first, last));
    }
    (end == length && starts[first + 1] == at + 1)
        .then_some((first + 1, last + 1))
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

/// `edit` where it stands once the edits `above` it are made too.
pub fn settled(edit: &Edit, above: &[Edit]) -> Edit {
    let put: usize = above.iter().map(|edit| edit.text.len()).sum();
    let taken: u64 = above.iter().map(|edit| edit.len).sum();
    Edit { at: edit.at + put as u64 - taken, ..edit.clone() }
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
    pub(crate) fn lines_moved(&mut self, edits: &[Edit]) -> Option<Lines> {
        if let Some(broken) = self.buffer_state.marks.broken.take() {
            return Some(broken);
        }
        let index = self.buffer_state.marks.lines();
        lines(edits, self.whole(edits)?, index)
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

    /// `[`, `]` and `.` after `edits`: `batch_span` reads the text
    /// now held, which is every edit of this effect already applied;
    /// `carried` maps each edit's own start and end through the edits
    /// after it into that final state. `[` and `.` are the
    /// revision's own start, set once and never moved by an edit that
    /// joins it (a session's second keystroke and on); `]` is the
    /// revision's own end so far, and every edit of it, joining or
    /// not, reaches that far. Each line of a `:g` is a change of its
    /// own, so after one they are the last line's.
    pub(crate) fn mark_batch(
        &mut self,
        edits: &[Edit],
        starting: bool,
        typed: bool,
    ) {
        let Some(all) = self.batch_span(edits, typed) else { return };
        let all = self.buffer_state.marks.around.take().unwrap_or(all);
        if let Some(change) = self.buffer_state.undone.before.last_mut() {
            let (first, last) = change.lines;
            change.lines = (first.min(all.0.line), last.max(all.1.line));
            change.whole =
                starting && (edits.len() == 1 || change.put.is_none());
        }
        let last = edits.first().filter(|_| self.global.whole);
        let last = last.map(|low| settled(low, &edits[1..]));
        let last = last.and_then(|last| self.batch_span(&[last], typed));
        let (open, close) = last.unwrap_or(all);
        if starting {
            self.buffer_state.marks.local.insert('[', open);
            self.buffer_state.marks.local.insert('.', open);
        }
        self.buffer_state.marks.local.insert(']', close);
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
