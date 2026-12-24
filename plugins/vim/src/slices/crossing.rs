//! A `:s` whose pattern takes line breaks. A match runs on into the lines
//! below it, which go: the rest of the last of them then stands on the
//! line the match began on, and is searched there once more.

use alloc::string::String;
use alloc::vec::Vec;

use reovim_pattern::{Captures, Pattern, Spent, expand};

use crate::edits::Break;
use crate::marks::Marks;
use crate::slices::Substitution;
use crate::{Vim, edited};

type Match = (usize, usize, Captures);

/// What a [`Substitution`] over line breaks holds beside its edits.
#[derive(Debug, Default)]
pub struct Crossing {
    /// The text with a newline after its last line, where it has none: a
    /// `\n` matches there too.
    ended: Option<String>,
    /// The text's last line; counted once, not for each line.
    bottom: usize,
    /// Each line is a range of its own, as a `:g` gives them.
    pub apart: bool,
    /// The break itself for nothing: the lines are joined.
    pub joins: bool,
    /// The line under way, which its last match joined with the next.
    row: Option<Row>,
    /// The lines that went and came, for the places on them.
    pub breaks: Vec<Break>,
    /// Where the last line changed ended in the old text.
    pub end: usize,
}

/// One line as a `:s` leaves it, up to the last match.
#[derive(Debug, Default)]
pub struct Row {
    /// The line it began on, and where that starts.
    line: usize,
    start: usize,
    new: String,
    /// How far the old text is in `new`, and where the next match may
    /// begin: a char further on, past an empty match.
    at: usize,
    from: usize,
    hit: bool,
    /// The last match took a line break.
    joined: bool,
}

impl Row {
    /// Put the next match in its place, one that begins at `upto` or
    /// before. An empty match right behind the last one is not one.
    fn replace(
        &mut self,
        text: &str,
        upto: usize,
        (pattern, replacement, all): (&Pattern, &str, bool),
    ) -> Result<bool, Spent> {
        let before = self.joined.then_some(self.new.as_str());
        let mut found = pattern.find_after(text, (self.from, upto), before)?;
        let again = |end: usize| self.hit && end == self.at;
        if found.as_ref().is_some_and(|found| again(found.1)) {
            found = self.further(text, upto, (pattern, all))?;
        }
        let Some((start, end, caps)) = found else { return Ok(false) };
        self.new.push_str(&text[self.at..start]);
        self.new.push_str(&expand(replacement, text, &caps));
        (self.at, self.from, self.hit) = (end, end, true);
        self.joined = end > upto;
        Ok(true)
    }

    /// The match that begins a char on, or behind it, where a line has
    /// more than one.
    fn further(
        &mut self,
        text: &str,
        upto: usize,
        (pattern, all): (&Pattern, bool),
    ) -> Result<Option<Match>, Spent> {
        if !all || self.from >= upto {
            return Ok(None);
        }
        let past = text[self.from..].chars().next();
        self.from += past.map_or(0, char::len_utf8);
        if self.from == upto && !pattern.takes_break() {
            return Ok(None);
        }
        pattern.find_after(text, (self.from, upto), None)
    }
}

/// `line` with its matches replaced, or `None` when there are none,
/// or [`Spent`] when the matcher never found out. An empty match at
/// the line's end is not one after the first try.
pub fn substituted(
    line: &str,
    pattern: &Pattern,
    replacement: &str,
    all: bool,
) -> Result<Option<String>, Spent> {
    let mut row = Row::default();
    row.new.reserve(line.len());
    let by = (pattern, replacement, all);
    while row.replace(line, line.len(), by)? && all && row.at < line.len() {}
    let Row { hit, mut new, at, .. } = row;
    Ok(hit.then(|| {
        new.push_str(&line[at..]);
        new
    }))
}

impl Substitution {
    /// The next line's matches, up to the first that takes a break.
    pub fn cross(&mut self, on: &mut Crossing, vim: &Vim) -> Result<(), Spent> {
        let marks = &vim.buffer_state.marks;
        let line = self.over[self.done];
        if on.joins {
            self.join(on, line, vim);
            return Ok(());
        }
        let text = on.ended.as_ref().unwrap_or(&vim.buffer_state.text);
        let (start, end) = marks.span(line);
        let mut row = on.row.take().unwrap_or_else(|| Row {
            line,
            start,
            at: start,
            from: start,
            ..Row::default()
        });
        let by = (&self.pattern, self.replacement.as_str(), self.all);
        while row.replace(text, end, by)? && row.at <= end && self.all {}
        let broken = text[end..row.at.max(end)].matches('\n').count();
        let last = (line + broken).min(on.bottom);
        let rest = &self.over[self.done..];
        let next = rest.partition_point(|&over| over < last);
        let on_range = !on.apart && rest.get(next) == Some(&last);
        if broken > 0 && on_range && row.at < text.len() {
            self.done += next;
            on.row = Some(row);
            return Ok(());
        }
        self.done += rest.partition_point(|&over| over <= last);
        self.ended(on, row, (last, vim));
        Ok(())
    }

    /// The edit of `row`, whose last match ended on line `last`.
    fn ended(
        &mut self,
        on: &mut Crossing,
        row: Row,
        (last, vim): (usize, &Vim),
    ) {
        if !row.hit {
            return;
        }
        let end = vim.buffer_state.marks.span(last).1;
        on.end = end;
        let mut new = row.new;
        // A match that took the text's last newline leaves no rest.
        new.push_str(vim.buffer_state.text.get(row.at..end).unwrap_or(""));
        let put = new.matches('\n').count();
        if put > 0 || last > row.line {
            on.broken((row.line + 1, last + 1), put, false);
        }
        self.edits.push(vim.rebuilt(row.start, end, new));
    }

    /// The break between `line` and the next goes, as `gJ` takes it.
    fn join(&mut self, on: &mut Crossing, line: usize, vim: &Vim) {
        self.done += 1;
        let gone = on.breaks.last().map_or(0, |last| last.to);
        if line == on.bottom || (on.apart && line < gone) {
            return;
        }
        let (_, end) = vim.buffer_state.marks.span(line);
        self.edits.push(edited(end, 1, String::new(), true));
        on.end = vim.buffer_state.marks.span(line + 1).1;
        if line < gone {
            on.longer();
        } else {
            on.broken((line + 1, line + 2), 0, true);
        }
    }

    /// The work stops here: what the line under way has so far stands.
    pub fn cut(&mut self, vim: &Vim) {
        let Some(mut on) = self.crossing.take() else { return };
        if let Some(row) = on.row.take() {
            let line = self.over[self.done];
            self.done += 1;
            self.ended(&mut on, row, (line, vim));
        }
        self.crossing = Some(on);
    }
}

impl Crossing {
    pub fn new(vim: &Vim, pattern: &Pattern, apart: bool, joins: bool) -> Self {
        let ended = vim.ended_text(pattern);
        let bottom = vim.line_count() - 1;
        Self { ended, bottom, apart, joins, ..Self::default() }
    }

    /// Lines `from..to` went, with `put` new ones in their place.
    fn broken(&mut self, (from, to): (usize, usize), put: usize, joins: bool) {
        let before =
            self.breaks.last().map_or(from, |last| last.now + (from - last.to));
        let now = before + put;
        self.breaks.push(Break { from, to, now, fallen: now - 1, joins });
    }

    /// The last lines joined take one more.
    fn longer(&mut self) {
        self.breaks.last_mut().into_iter().for_each(|last| last.to += 1);
    }
}

impl Vim {
    /// The text with the newline its last line lacks, where `pattern`
    /// could take one.
    pub(crate) fn ended_text(&self, pattern: &Pattern) -> Option<String> {
        let text: &str = &self.buffer_state.text;
        let lacks = pattern.takes_break() && !text.ends_with('\n');
        lacks.then(|| alloc::format!("{text}\n"))
    }

    /// Whether a match of `pattern` begins on line `line`; `ended` is
    /// [`Self::ended_text`]'s.
    pub(crate) fn begins_on(
        &self,
        line: usize,
        pattern: &Pattern,
        ended: Option<&str>,
    ) -> Result<bool, Spent> {
        let text = ended.unwrap_or(&self.buffer_state.text);
        let marks: &Marks = &self.buffer_state.marks;
        let (start, end) = marks.span(line);
        let found = if pattern.takes_break() {
            pattern.find_after(text, (start, end), None)
        } else {
            pattern.find(&text[start..end], 0)
        };
        found.map(|found| found.is_some())
    }
}
