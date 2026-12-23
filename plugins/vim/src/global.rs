//! Global command selection and line deletion.

use alloc::collections::VecDeque;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::iter::once;

use reovim_pattern::{Pattern, Spent};

use crate::bins::canonical;
use crate::edits::spliced;
use crate::operator::{Extent, Operator, Took};
use crate::{Edit, Effect, Kind, Register, Vim, counted, edited, ex_parts};

/// A run's still-live lines and its Ex command.
#[derive(Debug, Default)]
pub struct Global {
    pub(crate) lines: VecDeque<usize>,
    pub(crate) command: String,
    pub(crate) busy: bool,
    /// The cursor and the wanted column an undo of the run goes back to.
    from: (Option<(usize, usize)>, usize),
    /// Whether the command is a `:s` or a `:d` of the marked line alone,
    /// which then goes over all of them at once.
    pub(crate) whole: bool,
    /// Once a `:d` went over all of them: whether it took the last line
    /// of the text.
    gone: Option<bool>,
}

/// What `:d` was given: a register, and how many lines from the last of
/// its range on.
struct Taking {
    register: Option<char>,
    count: Option<usize>,
}

impl Vim {
    /// Select everything before any command changes the text.
    pub fn picked(
        &mut self,
        range: (usize, usize),
        spec: &str,
        invert: bool,
    ) -> bool {
        if self.global.busy {
            self.error("E147: Cannot do :global recursive");
            return false;
        }
        if !self.macros.fed {
            self.macros.joined = false;
        }
        let Some(delimiter) = spec.chars().next() else {
            self.error("E148: Regular expression missing from global");
            return false;
        };
        let rest = &spec[delimiter.len_utf8()..];
        let (pattern, command) = split(rest, delimiter);
        let source = if pattern.is_empty() {
            self.search.pattern.clone()
        } else {
            String::from(pattern)
        };
        self.search.pattern.clone_from(&source);
        let options = self.search.options;
        let Some(pattern) =
            Pattern::parse(&source, options.ignorecase, options.smartcase)
        else {
            self.not_found();
            return false;
        };
        let found: Result<VecDeque<_>, Spent> = self
            .buffer_state
            .text
            .split('\n')
            .take(self.line_count())
            .enumerate()
            .skip(range.0)
            .take(
                range.1.min(self.line_count() - 1).saturating_sub(range.0) + 1,
            )
            .filter_map(|(line, text)| {
                pattern
                    .find(text, 0)
                    .map(|found| (found.is_some() != invert).then_some(line))
                    .transpose()
            })
            .collect();
        let Ok(lines) = found else {
            self.too_costly();
            return false;
        };
        let word = if invert { "found in every line" } else { "not found" };
        if lines.is_empty() {
            self.noted(4, format!("Pattern {word}: {source}"));
            return false;
        }
        self.undo_to_typed();
        let undone = &mut self.buffer_state.undone;
        let from = (undone.saved.take(), undone.want);
        let (address, name, ..) = ex_parts(command);
        let alone = matches!(canonical(name), "substitute" | "delete");
        self.global = Global {
            lines,
            command: command.into(),
            busy: true,
            from,
            whole: alone && address.is_empty(),
            gone: None,
        };
        self.set_previous();
        true
    }

    /// The selection retired, however the run of it ended: the lines
    /// it had left go with it, and a `:global` may begin again.
    pub fn unpicked(&mut self) {
        self.global = Global::default();
    }

    /// The command runs after this borrow ends, through the usual path.
    pub fn next_marked(&mut self) -> Option<Effect> {
        let line = self.global.lines.pop_front()?;
        self.window.cursor = self.line_at(line)?;
        self.window.want = self.wanted();
        let command = self.global.command.clone();
        Some(self.ex(&command))
    }

    /// An undo goes back to where the line was typed, or to where the
    /// selection it was typed over was started.
    pub(crate) fn undo_to_typed(&mut self) {
        if self.global.busy {
            let undone = &mut self.buffer_state.undone;
            (undone.saved, undone.want) = self.global.from;
        } else if self.prompt.selected {
            self.undo_to_selection();
        } else {
            self.buffer_state.undone.saved = Some(self.position());
        }
    }

    /// The lines a `:s` or `:d` goes over: those of `range`, or every
    /// line a `:g` with nothing but it has left, the one in hand first.
    pub(crate) fn lines_over(&mut self, range: (usize, usize)) -> Vec<usize> {
        if self.global.whole {
            let rest = core::mem::take(&mut self.global.lines);
            return once(range.0).chain(rest).collect();
        }
        (range.0..=range.1.min(self.line_count() - 1)).collect()
    }

    /// Delete whole lines, using the normal operator's register policy.
    /// `arg` is `[register] [count]`; a count takes that many lines from
    /// the last of `range` on.
    pub fn delete(&mut self, range: (usize, usize), arg: &str) -> Effect {
        let Taking { register: name, count } = match taking(arg) {
            Ok(taking) => taking,
            Err(message) => {
                self.error(message);
                return Effect::Nothing;
            }
        };
        if self.global.whole {
            let marked = self.lines_over(range);
            return self.delete_marked(&marked, name, count.unwrap_or(1));
        }
        let last = self.line_count() - 1;
        let range = count.map_or(range, |count| {
            (range.1, range.1.saturating_add(count - 1).min(last))
        });
        let Some(from) = self.line_at(range.0) else { return Effect::Nothing };
        let to = self.line_at(range.1).unwrap_or_else(|| self.bound());
        self.pending.register = name;
        self.undo_to_typed();
        let effect =
            self.apply(Operator::Delete, (from, to, Extent::Linewise), false);
        self.window.cursor =
            self.first_non_blank(self.line_start(self.window.cursor));
        self.window.want = self.wanted();
        effect
    }

    /// `count` lines from each of `marked` deleted, as one change. A
    /// marked line that goes with one above it takes none of its own.
    fn delete_marked(
        &mut self,
        marked: &[usize],
        name: Option<char>,
        count: usize,
    ) -> Effect {
        if self.buffer_state.text.is_empty() {
            return Effect::Nothing;
        }
        self.undo_to_typed();
        let last = self.line_count() - 1;
        let taken = deletions(marked, count, last);
        self.global.gone = Some(taken.last().is_some_and(|run| run.1 == last));
        self.take_lines(&taken, name);
        let mut edits = self.lines_gone(&taken);
        let (from, len, new) = spliced(&self.buffer_state.text, &edits);
        self.swap(from, len, &new);
        // The line after the last deleted one, or the last there is.
        let put = edits.last().map_or(0, |low| low.text.len());
        let at = (from + new.len() - put).min(self.bound());
        self.window.cursor = self.first_non_blank(at);
        self.joining = false;
        edits.reverse();
        edits[0].join = false;
        Effect::Edits(edits)
    }

    /// The cursor after a `:d` over all the lines, once the folds are
    /// moved: a marker may be gone with a line. Past the text's end is
    /// its last line, or the closed fold that line is in.
    pub(crate) fn lines_left(&mut self) {
        let Some(past) = self.global.gone.take() else { return };
        if past {
            let start = self.drawn_line(self.window.cursor).0;
            self.window.cursor = self.first_non_blank(start);
        }
        self.window.want = self.wanted();
    }

    /// `taken`, first and last line of each deletion, in the registers.
    /// The numbered ones hold nine, so of those before only a register
    /// that appends holds anything.
    fn take_lines(&mut self, taken: &[(usize, usize)], name: Option<char>) {
        let text = |&(from, to): &(usize, usize)| {
            let marks = &self.buffer_state.marks;
            &self.buffer_state.text[marks.span(from).0..marks.span(to).1]
        };
        let (early, late) = taken.split_at(taken.len().saturating_sub(9));
        let mut texts: Vec<String> = Vec::new();
        if !early.is_empty() && name.is_some_and(|c| c.is_ascii_uppercase()) {
            let early: Vec<&str> = early.iter().map(text).collect();
            texts.push(early.join("\n"));
        }
        texts.extend(late.iter().map(|run| String::from(text(run))));
        for text in texts {
            self.pending.register = name;
            let register = Register { text, kind: Kind::Line };
            self.store(register, Took::Delete { one: false });
        }
    }

    /// The edits that take the lines of `taken`, top to bottom, those
    /// that follow one another as one.
    fn lines_gone(&self, taken: &[(usize, usize)]) -> Vec<Edit> {
        let marks = &self.buffer_state.marks;
        let mut gone = 0;
        let mut edits = Vec::new();
        for runs in taken.chunk_by(|above, below| above.1 + 1 == below.0) {
            let from = marks.span(runs[0].0).0;
            let to = marks.span(runs[runs.len() - 1].1).1;
            let (at, len) = self.whole_lines(from, to);
            edits.push(edited(at, len, String::new(), true));
            gone += len;
        }
        // Only the last may reach the end of the text, and with nothing
        // left above it no line is owed its own.
        if let Some(low) = edits.last_mut()
            && counted(low.at + low.len) > gone
        {
            self.owed_eol(counted(low.at), counted(low.len), &mut low.text);
        }
        edits
    }

    /// Pass two peeks; the frame remains responsible for taking the bell.
    #[must_use]
    pub const fn ringing(&self) -> bool {
        self.bell
    }
}

/// The first and last line of each deletion of `count` lines from one of
/// `marked`, `last` being the text's last.
fn deletions(
    marked: &[usize],
    count: usize,
    last: usize,
) -> Vec<(usize, usize)> {
    let mut taken: Vec<(usize, usize)> = Vec::new();
    for &line in marked {
        if taken.last().is_none_or(|run| run.1 < line) {
            let to = line.saturating_add(count - 1).min(last);
            taken.push((line, to));
        }
    }
    taken
}

/// `[register] [count]`, as nvim reads them: a digit starts a count.
fn taking(arg: &str) -> Result<Taking, &'static str> {
    let register = arg.chars().next().filter(|c| {
        c.is_ascii_alphabetic() || matches!(c, '_' | '+' | '*' | '-')
    });
    let rest = arg[register.map_or(0, char::len_utf8)..].trim_start();
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let (count, rest) = rest.split_at(digits);
    if !rest.is_empty() {
        return Err("E488: Trailing characters");
    }
    // A count past any number there is takes every line, as one does.
    let count = (digits > 0).then(|| count.parse().unwrap_or(usize::MAX));
    if count == Some(0) {
        return Err("E939: Positive count required");
    }
    Ok(Taking { register, count })
}

/// Keep the command whole, including any further delimiters of its own.
fn split(spec: &str, delimiter: char) -> (&str, &str) {
    let mut escaped = false;
    for (at, c) in spec.char_indices() {
        if c == delimiter && !escaped {
            return (&spec[..at], &spec[at + c.len_utf8()..]);
        }
        escaped = c == '\\' && !escaped;
    }
    (spec, "")
}

#[cfg(test)]
mod tests {
    use alloc::collections::VecDeque;
    use alloc::string::String;

    use crate::{Effect, Kind, Vim};

    fn on(text: &str) -> Vim {
        let mut vim = Vim::default();
        vim.loaded(text.as_bytes());
        vim
    }

    #[test]
    fn a_spent_pattern_marks_nothing_and_says_e363() {
        let text = alloc::format!("{}\nc\n", "a".repeat(30));
        let mut vim = on(&text);
        assert!(!vim.picked((0, 1), r"/\(a*\)*b/d", false));
        assert!(vim.message.starts_with("E363:"));
        assert!(vim.ringing());
        assert_eq!(vim.text(), text);
        assert_eq!(vim.global.lines, VecDeque::new());
        assert!(!vim.global.busy);
    }

    #[test]
    fn the_marked_lines_are_the_matches_or_the_rest() {
        let cases = [
            ((0, 2), "/x/d", false, &[0, 2][..]),
            ((0, 2), "/x/d", true, &[1][..]),
            ((1, 2), "/x/d", false, &[2][..]),
            ((0, 2), "#x#d", false, &[0, 2][..]),
            ((0, 2), r"/\/x/d", false, &[0][..]),
            ((0, 2), "//d", false, &[0, 2][..]),
        ];
        for (range, spec, invert, expected) in cases {
            let mut vim = on("a/x\nb\nc x\n");
            vim.search.pattern = String::from("x");
            assert!(vim.picked(range, spec, invert), "{spec}");
            assert_eq!(vim.global.lines, expected.to_vec(), "{spec}");
            assert_eq!(vim.global.command, "d");
            assert!(vim.global.busy);
        }
        let mut vim = on("a\n");
        assert!(!vim.picked((0, 0), "", false));
        assert!(vim.message.starts_with("E148:"));
        assert!(!vim.picked((0, 0), r"/\(/d", false));
        assert!(vim.message.starts_with("E486:"));
    }

    #[test]
    fn no_line_marked_says_so_and_rings_no_bell() {
        let mut vim = on("a\nb\n");
        assert!(!vim.picked((0, 1), "/zzz/d", false));
        assert_eq!(vim.message, "Pattern not found: zzz");
        assert!(!vim.ringing());
        assert!(!vim.picked((0, 1), "/./d", true));
        assert_eq!(vim.message, "Pattern found in every line: .");
        assert!(!vim.ringing());
        assert!(!vim.global.busy);
    }

    #[test]
    fn a_global_while_one_runs_is_e147() {
        let mut vim = on("a\na\n");
        assert!(vim.picked((0, 1), "/a/d", false));
        let before = vim.global.lines.clone();
        assert!(!vim.picked((0, 1), "/a/d", false));
        assert_eq!(vim.message, "E147: Cannot do :global recursive");
        assert_eq!(vim.global.lines, before);
        assert!(vim.global.busy);
    }

    #[test]
    fn a_run_over_five_thousand_lines_ends() {
        let mut vim = on(&"a\n".repeat(5000));
        assert!(vim.picked((0, 4999), "/^/d", false));
        while vim.next_marked().is_some() {
            let before = vim.position();
            let mut effect = vim.delete((before.0, before.0), "");
            vim.changing(before, &mut effect, false);
        }
        assert!(vim.text().is_empty() || vim.text() == "\n");
        assert_eq!(vim.position(), (0, 0));
        assert_eq!(vim.register().unwrap().text, "a");
    }

    #[test]
    fn delete_fills_the_register_and_lands_on_the_first_non_blank() {
        let mut vim = on("  a\n  b\n  c\n");
        let made = vim.ran(|vim| vim.delete((0, 0), "q"));
        assert_ne!(made, Effect::Nothing);
        assert_eq!(vim.text(), "  b\n  c\n");
        assert_eq!(vim.position(), (0, 2));
        assert_eq!(vim.window.want, vim.wanted());
        assert!(!vim.keep_want);
        assert_eq!(vim.registers.get(&'q').unwrap().text, "  a");
        assert_eq!(vim.registers.get(&'q').unwrap().kind, Kind::Line);
        assert_eq!(vim.delete((0, 0), "2 3"), Effect::Nothing);
        assert_eq!(vim.message, "E488: Trailing characters");
        assert_eq!(vim.text(), "  b\n  c\n");
    }
}
