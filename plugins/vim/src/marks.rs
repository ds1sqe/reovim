//! Positions that survive edits: a line and a column, never a byte
//! offset into the text, one Buffer's local table of them, and
//! `moved`, the one door through which every edit reaches them.
//!
//! The bytes an edit removed are gone by the time `Vim::marked` sees
//! it, so a mark cannot be found by re-reading the text: `starts`
//! keeps each line's own first byte, as it stood before the edit,
//! and `moved` reads it, then brings it up to date for the next one.

use alloc::collections::{BTreeMap, VecDeque};
use alloc::vec::Vec;

use reovim_kernel_interface::Rd;

use crate::edits::{Lines, Moves};
use crate::jumps::Jump;
use crate::{BufferState, Edit, Mode, Vim, counted};

/// A line and a column, both from 0, the column in bytes.
///
/// How nvim keeps a position (`:help getpos`), and so how `moved`
/// keeps one too, one unit with the edits it moves through, which are
/// bytes themselves.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub struct Pos {
    pub line: usize,
    pub column: usize,
}

/// One Buffer's marks: the local table, `a`-`z` and `' [ ] < > .`,
/// and the index `moved` reads and keeps up to date.
#[derive(Debug)]
pub struct Marks {
    pub(crate) local: BTreeMap<char, Pos>,
    /// Every line's own start: `{0}` and, for each `\n` in the text,
    /// the byte after it — a final `\n` included, so a text that
    /// ends with one has one more entry than it has lines.
    starts: Vec<usize>,
    /// The text's own length, kept apart from `starts`: the text's
    /// last line may have no `\n` of its own to make its end an
    /// entry there.
    length: usize,
    /// The next edit changes lines where they stand, a new case or
    /// indent: a mark on one stays, though the edit covers its text.
    pub(crate) in_place: bool,
    /// `[` and `]` of the next edits, where an operator was on rows it
    /// had nothing to change in too.
    pub(crate) around: Option<(Pos, Pos)>,
    /// How the next edits move the places, where their maker knows it.
    pub(crate) broken: Option<Lines>,
}

impl Default for Marks {
    /// The index of an empty text: one start, at byte 0. `starts`
    /// must never be empty; `reindex_after` only ever carries a `0`
    /// through, never invents one.
    fn default() -> Self {
        Self {
            local: BTreeMap::new(),
            starts: alloc::vec![0],
            length: 0,
            in_place: false,
            around: None,
            broken: None,
        }
    }
}

/// `starts` and `length` together, `moved`'s own two threaded through
/// every free function below it as one argument, apart for clippy's
/// nesting bound in `moved`.
type Index<'a> = (&'a [usize], usize);

/// The line byte `at` falls on.
pub fn line_of(starts: &[usize], at: usize) -> usize {
    starts.partition_point(|&s| s <= at).saturating_sub(1)
}

/// `pos`, an old position, moved by `edit` over `index` (`starts`
/// with `length` after them): `None` when a line it took removes it,
/// the new position otherwise, unchanged when its line is past what
/// `starts` describes (a file mark of a Buffer not yet read whole).
/// A column never moves for an edit on its own line, nvim's rule; a
/// later line merged into it instead has its column found afresh,
/// the merge arm below.
fn move_one(index: Index<'_>, pos: Pos, moves: &Moves<'_>) -> Option<Pos> {
    let (starts, length) = index;
    let Some(&start) = starts.get(pos.line) else { return Some(pos) };
    let edit = match moves {
        Moves::One(edit) => edit,
        Moves::Lines(all) => {
            return all.place(pos, starts);
        }
    };
    let (at, len) = (counted(edit.at), counted(edit.len));
    let end = starts.get(pos.line + 1).copied().unwrap_or(length);
    let reach = at + len;
    if end <= at {
        return Some(pos);
    }
    // Past the edit: a line whose own start the edit does not reach,
    // or one an insert of nothing lands exactly on (which it pushes
    // forward, never merges into); a removal that reaches exactly to
    // a line's start takes the `\n` before it and must reach the
    // merge arm below instead.
    if start > reach || (len == 0 && start == reach) {
        let inserted = edit.text.matches('\n').count();
        let removed =
            starts.iter().skip(1).filter(|&&s| at < s && s <= reach).count();
        let new_line = (pos.line + inserted).saturating_sub(removed);
        return Some(Pos { line: new_line, ..pos });
    }
    // A line has its own `\n` unless it is the text's very last and
    // the text does not end in one, the one case with no `starts`
    // entry after its own.
    let taken = if pos.line + 1 < starts.len() {
        at <= start && end <= reach
    } else {
        at < start && end <= reach
    };
    if taken {
        return None;
    }
    if start <= at {
        return Some(pos);
    }
    let inserted = edit.text.matches('\n').count();
    let start_line = line_of(starts, at);
    // `prefix` is the edit's own start line's own bytes before it,
    // only real when the merged line stays that one: a `\n` inside
    // `edit.text` starts a line of its own, with no bytes of the
    // edit's start line before it at all.
    let prefix = if inserted == 0 { at - starts[start_line] } else { 0 };
    let boundary = reach.saturating_sub(start);
    let tail = edit
        .text
        .rfind('\n')
        .map_or(edit.text.len(), |i| edit.text.len() - i - 1);
    let column = (prefix + tail + pos.column).saturating_sub(boundary);
    Some(Pos { line: start_line + inserted, column })
}

/// The line in place of the taken one `pos` is on.
fn fallen(index: Index<'_>, pos: Pos, moves: &Moves<'_>) -> usize {
    match moves {
        Moves::One(edit) => line_of(index.0, counted(edit.at)),
        Moves::Lines(all) => all.line(pos.line).unwrap_or_else(|line| line),
    }
}

/// A local mark's own place in `local.retain`: moved with `edit` and
/// kept, dropped for a letter a wholly taken line removed, or
/// relocated to the edit's own line for `[ ] < > . '`, which `gv` and
/// a range end need when the line they named is gone.
fn retain_local(
    index: Index<'_>,
    name: char,
    pos: &mut Pos,
    moves: &Moves<'_>,
) -> bool {
    if let Some(new) = move_one(index, *pos, moves) {
        *pos = new;
        return true;
    }
    if name.is_ascii_lowercase() {
        return false;
    }
    pos.line = fallen(index, *pos, moves);
    true
}

/// A file mark's own place in `files.retain`: another source's left
/// alone, this one's moved with `edit` and kept, or dropped when the
/// line it named was wholly taken.
fn retain_file(
    index: Index<'_>,
    source: Rd,
    rd: Rd,
    pos: &mut Pos,
    moves: &Moves<'_>,
) -> bool {
    if rd != source {
        return true;
    }
    let Some(new) = move_one(index, *pos, moves) else { return false };
    *pos = new;
    true
}

/// Every file mark of `source`, moved with `edit` and kept: a free
/// function, apart for clippy's nesting bound.
fn retain_files(
    index: Index<'_>,
    source: Rd,
    files: &mut BTreeMap<char, (Rd, Pos)>,
    moves: &Moves<'_>,
) {
    files.retain(|_, (rd, pos)| retain_file(index, source, *rd, pos, moves));
}

/// Move the sorted run once per edit, counting its newlines only once.
fn move_lines(
    index: Index<'_>,
    lines: &mut VecDeque<usize>,
    moves: &Moves<'_>,
) {
    let (starts, length) = index;
    let edit = match moves {
        Moves::One(edit) => edit,
        Moves::Lines(all) => {
            return lines.retain_mut(|line| {
                all.line(*line).map(|now| *line = now).is_ok()
            });
        }
    };
    let (at, len) = (counted(edit.at), counted(edit.len));
    let first = line_of(starts, at);
    let reach = at + len;
    let removed = starts.partition_point(|&s| s <= reach) - first - 1;
    let inserted = edit.text.matches('\n').count();
    lines.retain_mut(|line| {
        let start = starts[*line];
        let end = starts.get(*line + 1).copied().unwrap_or(length);
        let whole = if *line + 1 < starts.len() {
            at <= start && end <= reach
        } else {
            at < start && end <= reach
        };
        if whole && len > 0 {
            return false;
        }
        if start > reach || (len == 0 && start == reach) {
            *line = (*line + inserted).saturating_sub(removed);
        } else if start > at {
            *line = first + inserted;
        }
        true
    });
}

impl Marks {
    /// Every place keeps its line and column through a single edit.
    /// Other edits of the same change may take lines or bring them.
    fn stays(&self, moves: &Moves<'_>) -> bool {
        let Moves::One(edit) = moves else { return false };
        let (at, len) = (counted(edit.at), counted(edit.len));
        let line = |at| line_of(&self.starts, at);
        self.in_place
            && line(at + len) - line(at) == edit.text.matches('\n').count()
    }

    /// The start and end of line `line`, which the text has.
    pub(crate) fn span(&self, line: usize) -> (usize, usize) {
        let next = self.starts.get(line + 1).map(|next| next - 1);
        (self.starts[line], next.unwrap_or(self.length))
    }

    pub(crate) fn window_position(&self, pos: Pos, moves: &Moves<'_>) -> Pos {
        if self.stays(moves) {
            return pos;
        }
        let index = (self.starts.as_slice(), self.length);
        move_one(index, pos, moves).unwrap_or_else(|| Pos {
            line: fallen(index, pos, moves),
            column: 0,
        })
    }

    pub(crate) fn window_jumps(
        &self,
        jumps: &mut [Jump],
        source: Option<Rd>,
        moves: &Moves<'_>,
    ) {
        if self.stays(moves) {
            return;
        }
        let index = (self.starts.as_slice(), self.length);
        for jump in jumps.iter_mut().filter(|jump| jump.source == source) {
            retain_local(index, '\'', &mut jump.pos, moves);
        }
    }

    /// Every local mark, of `files` every one whose source is
    /// `source`, and of `jumps` every one of `source` too (`None`
    /// included, a Buffer over nothing moving its own; never dropped
    /// for a wholly taken line, `retain_local`'s own rule for `'` and
    /// the other special marks), moved by `moves`. The global run's
    /// sorted `lines` shift or disappear with their text. `starts`
    /// and `length` are brought up to date after.
    pub(crate) fn moved(
        &mut self,
        moves: &Moves<'_>,
        files: &mut BTreeMap<char, (Rd, Pos)>,
        jumps: &mut [Jump],
        source: Option<Rd>,
        lines: &mut VecDeque<usize>,
    ) {
        let stays = self.stays(moves);
        self.in_place = false;
        if stays {
            return self.reindex_after(moves.whole());
        }
        let Self { local, starts, length, .. } = self;
        let index = (starts.as_slice(), *length);
        local.retain(|&name, pos| retain_local(index, name, pos, moves));
        if let Some(source) = source {
            retain_files(index, source, files, moves);
        }
        for jump in jumps.iter_mut().filter(|jump| jump.source == source) {
            retain_local(index, '\'', &mut jump.pos, moves);
        }
        move_lines(index, lines, moves);
        self.reindex_after(moves.whole());
    }

    /// `starts` and `length` after `edit`: every line start before it
    /// unchanged, the ones `edit.text` itself starts spliced in, then
    /// every one after shifted by what it put in less what it took.
    /// Exact by construction: every real start the text has is
    /// always here, a final `\n` included, so nothing is ever
    /// rebuilt from scratch after this.
    fn reindex_after(&mut self, edit: &Edit) {
        let (at, len) = (counted(edit.at), counted(edit.len));
        let mut next: Vec<usize> =
            self.starts.iter().copied().take_while(|&s| s <= at).collect();
        let inserted = edit.text.match_indices('\n').map(|(i, _)| at + i + 1);
        next.extend(inserted);
        let tail = self.starts.iter().copied().filter(|&s| s > at + len);
        next.extend(tail.map(|s| s - len + edit.text.len()));
        self.starts = next;
        self.length = self.length - len + edit.text.len();
    }
}

/// The places in the text that the window in front keeps as bytes, as
/// lines and columns while the text changes. A command that changes it
/// places the cursor and where typing began itself.
#[derive(Clone, Copy, Debug)]
pub struct Held {
    cursor: Pos,
    /// Where the insert under way began.
    began: Option<Pos>,
    anchor: Pos,
    /// Where a `/` or `?` line was opened from a selection.
    origin: Option<Pos>,
}

impl Marks {
    /// The byte `at` as a place, before the edit `moved` is told of.
    pub(crate) fn place(&self, at: usize) -> Pos {
        let line = line_of(&self.starts, at);
        Pos { line, column: at - self.starts[line] }
    }

    /// The byte of `text` for `pos`: always one the cursor may take, on a
    /// char boundary.
    fn byte(&self, pos: Pos, text: &str) -> usize {
        let ended = usize::from(text.ends_with('\n'));
        let line = pos.line.min(self.starts.len().saturating_sub(1 + ended));
        let (start, end) = self.span(line);
        text.floor_char_boundary(start.saturating_add(pos.column).min(end))
    }
}

impl Vim {
    pub(crate) fn held_places(&self) -> Held {
        let place = |at| self.buffer_state.marks.place(at);
        let selected = matches!(self.prompt.before, Mode::Visual(_));
        let preview = self.preview.filter(|_| selected);
        Held {
            cursor: place(self.window.cursor),
            began: self.typing.start,
            anchor: place(self.window.anchor),
            origin: preview.map(|preview| place(preview.cursor)),
        }
    }

    /// Everything a person left in this text, in every window, moved.
    pub(crate) fn move_places(&mut self, moves: &Moves<'_>, held: &mut Held) {
        self.move_windows(moves);
        let marks = &self.buffer_state.marks;
        let place = |pos| marks.window_position(pos, moves);
        held.cursor = place(held.cursor);
        held.began = held.began.map(place);
        self.window.visual_origin = place(self.window.visual_origin);
        held.anchor = place(held.anchor);
        held.origin = held.origin.map(place);
        self.buffer_state.marks.moved(
            moves,
            &mut self.files,
            &mut self.window.jumps.list,
            self.window.source,
            &mut self.global.lines,
        );
    }

    /// `held` as bytes of the text as it is now.
    pub(crate) fn put_held(&mut self, held: &Held) {
        let BufferState { marks, text, .. } = &self.buffer_state;
        self.window.anchor = marks.byte(held.anchor, text);
        if let Some(preview) = &mut self.preview {
            let origin = held.origin.map(|pos| marks.byte(pos, text));
            preview.cursor = origin.unwrap_or(preview.cursor);
            preview.at = None;
        }
    }

    /// The text came from elsewhere: the cursor stays at its byte in Normal
    /// mode, but goes with the text, as the other end of a selection does,
    /// where a mode is open. The rows of a block insert may be others now,
    /// so what is typed is put in none of them.
    pub(crate) fn changed_outside(&mut self, held: &Held) {
        self.window.block = None;
        self.typing.start = held.began;
        self.window.cursor = if self.mode == Mode::Normal {
            self.window.cursor.min(self.bound())
        } else {
            self.byte_at(held.cursor)
        };
    }
}

impl Marks {
    /// Where each line starts, and the text's length.
    pub(crate) fn lines(&self) -> (&[usize], usize) {
        (&self.starts, self.length)
    }

    pub fn index(&mut self, text: &str) {
        self.broken = None;
        self.starts.clear();
        self.starts.push(0);
        self.starts.extend(text.match_indices('\n').map(|(at, _)| at + 1));
        self.length = text.len();
        self.in_place = false;
    }
}

#[cfg(test)]
mod tests {
    use alloc::collections::{BTreeMap, VecDeque};
    use alloc::string::String;
    use alloc::vec;
    use alloc::vec::Vec;

    use reovim_kernel_interface::Rd;

    use super::{Marks, Moves, Pos, move_one};
    use crate::jumps::Jump;
    use crate::{Edit, counted};

    fn edit(at: usize, len: usize, text: &str) -> Edit {
        crate::edited(at, len, String::from(text), false)
    }

    /// The starts and length `text` has, built fresh from it, the
    /// way `moved` would leave them for the same text.
    fn fresh(text: &str) -> (Vec<usize>, usize) {
        let mut starts = vec![0];
        let mut at = 0;
        while let Some(i) = text[at..].find('\n') {
            at += i + 1;
            starts.push(at);
        }
        (starts, text.len())
    }

    #[test]
    fn a_marked_line_below_an_edit_shifts_and_a_taken_one_goes() {
        let (starts, length) = fresh("a\nb\nc\nd\n");
        let mut marks = Marks { starts, length, ..Marks::default() };
        let mut lines = alloc::collections::VecDeque::from([1, 2, 3]);
        marks.moved(
            &Moves::One(&edit(2, 2, "")),
            &mut BTreeMap::new(),
            &mut [],
            None,
            &mut lines,
        );
        assert_eq!(lines, alloc::collections::VecDeque::from([1, 2]));
    }

    fn at(line: usize, column: usize) -> Pos {
        Pos { line, column }
    }

    /// `text`, `sets` as its starting local marks, moved by `edit`;
    /// its `starts` and `length`, read straight off it, must equal a
    /// fresh build of the text `edit` makes, on every case.
    fn moved_local(text: &str, sets: &[(char, Pos)], edit: &Edit) -> Marks {
        let (starts, length) = fresh(text);
        let mut marks = Marks { starts, length, ..Marks::default() };
        for &(name, pos) in sets {
            marks.local.insert(name, pos);
        }
        let mut files = BTreeMap::new();
        let mut jumps = Vec::new();
        marks.moved(
            &Moves::One(edit),
            &mut files,
            &mut jumps,
            None,
            &mut VecDeque::new(),
        );
        let mut after = String::from(text);
        let at = counted(edit.at);
        after.replace_range(at..at + counted(edit.len), &edit.text);
        let want = fresh(&after);
        assert_eq!(
            (marks.starts.clone(), marks.length),
            want,
            "index vs fresh"
        );
        marks
    }

    #[test]
    fn an_insert_before_the_marks_column_keeps_the_column() {
        let marks =
            moved_local("one two\n", &[('a', at(0, 4))], &edit(0, 0, "ab "));
        assert_eq!(marks.local[&'a'], at(0, 4), "the column is literal");
    }

    #[test]
    fn a_removal_that_starts_the_marks_own_line_keeps_the_column_too() {
        // "one two\n", a delete at the line's own start: nvim's own
        // column never moves for an edit on the mark's own line,
        // removal included, not only an insert.
        let marks =
            moved_local("one two\n", &[('a', at(0, 4))], &edit(0, 1, ""));
        assert_eq!(marks.local[&'a'], at(0, 4), "the column is literal");
    }

    #[test]
    fn a_line_put_above_shifts_the_mark_down() {
        let marks =
            moved_local("a\nb\n", &[('a', at(1, 0))], &edit(0, 0, "new\n"));
        assert_eq!(marks.local[&'a'], at(2, 0));
    }

    #[test]
    fn a_line_put_below_the_last_line_shifts_nothing_after_it() {
        // "a\nb\n" plus "c\n" appended at the text's own end: the mark
        // on "b" is untouched, and the index gains "c"'s start.
        let marks =
            moved_local("a\nb\n", &[('a', at(1, 0))], &edit(4, 0, "c\n"));
        assert_eq!(marks.local[&'a'], at(1, 0));
        assert_eq!((marks.starts, marks.length), (vec![0, 2, 4, 6], 6));
    }

    #[test]
    fn dd_of_the_marked_line_takes_it() {
        let marks =
            moved_local("a\nb\nc\n", &[('a', at(1, 0))], &edit(2, 2, ""));
        assert!(!marks.local.contains_key(&'a'));
    }

    #[test]
    fn dd_of_the_last_line_with_an_eol_takes_its_mark() {
        // "a\nb\nc\nd\n": `d`'s own `\n` is the edit's own end, not a
        // "last line" special case keyed off position.
        let marks =
            moved_local("a\nb\nc\nd\n", &[('a', at(3, 0))], &edit(6, 2, ""));
        assert!(!marks.local.contains_key(&'a'));
    }

    #[test]
    fn dd_of_the_last_line_with_no_eol_takes_the_newline_before_it_too() {
        // "a\nb\nc", no final `\n`: `dd` of "c" removes the `\n`
        // before it instead of one of its own, as `whole_lines` does.
        let marks = moved_local("a\nb\nc", &[('a', at(2, 0))], &edit(3, 2, ""));
        assert!(!marks.local.contains_key(&'a'));
    }

    #[test]
    fn a_removal_reaching_exactly_to_a_later_lines_start_merges_it() {
        // "one\ntwo\n", backspace at "two"'s own start: `Edit{3,1,""}`
        // takes the `\n` alone. The mark on "two"'s 'w' (1,1) must
        // reach the merge arm, not read as "past the edit".
        let marks =
            moved_local("one\ntwo\n", &[('a', at(1, 1))], &edit(3, 1, ""));
        assert_eq!(marks.local[&'a'], at(0, 4), "onto 'w', now in line 0");
    }

    #[test]
    fn a_charwise_delete_across_three_lines_moves_what_survives() {
        // "one\ntwo\nthree\n": from byte 3 ("one"'s own `\n`) through
        // byte 10 exclusive takes "\ntwo\nth" whole, "one" and
        // "ree\n" left joined as one line.
        let marks = moved_local(
            "one\ntwo\nthree\n",
            &[('m', at(1, 1)), ('e', at(2, 2))],
            &edit(3, 7, ""),
        );
        assert!(!marks.local.contains_key(&'m'), "the wholly taken middle");
        assert_eq!(marks.local[&'e'], at(0, 3), "the tail, merged in");
    }

    #[test]
    fn a_put_below_shifts_a_mark_on_a_later_line() {
        let marks =
            moved_local("a\nb\nc\n", &[('a', at(2, 0))], &edit(2, 0, "new\n"));
        assert_eq!(marks.local[&'a'], at(3, 0));
    }

    #[test]
    fn a_special_mark_taken_with_its_line_lands_on_the_edits_first_line() {
        // `[` on the deleted middle line goes to the edit's own start
        // line instead of vanishing, unlike a letter mark.
        let marks = moved_local(
            "a\nb\nc\n",
            &[('[', at(1, 0)), ('a', at(1, 0))],
            &edit(2, 2, ""),
        );
        assert_eq!(marks.local[&'['], at(1, 0), "kept, on the edit's line");
        assert!(!marks.local.contains_key(&'a'), "a letter mark is taken");
    }

    #[test]
    fn a_join_seam_moves_a_mark_on_the_second_line_to_where_it_joins() {
        // "one\ntwo\n": a `J`-shaped seam edit replacing the `\n`
        // ending "one" with a space.
        let marks =
            moved_local("one\ntwo\n", &[('a', at(1, 1))], &edit(3, 1, " "));
        assert_eq!(marks.local[&'a'], at(0, 5), "onto the 'w' of two");
    }

    #[test]
    fn a_multiline_edit_finds_the_tail_on_its_own_last_line_not_the_first() {
        // "one\ntwo\nthree\n", `Edit{2,4,"X\nY"}` replaces "e\ntw" with
        // "X\nY": the mark's own 'o' (two's own) survives as "Yo"'s
        // second char, on the line the edit's `\n` starts, not on
        // "onX", the edit's own first line, which has no part of it.
        let marks = moved_local(
            "one\ntwo\nthree\n",
            &[('a', at(1, 2))],
            &edit(2, 4, "X\nY"),
        );
        assert_eq!(marks.local[&'a'], at(1, 1), "onto 'o', now on Yo");
    }

    #[test]
    fn a_join_seam_across_multibyte_lines_moves_the_column_in_bytes() {
        // "é\nçxyz\n": `é` and `ç` are two bytes each, so a char count
        // would be wrong here where a byte offset is not. The seam
        // (`é`'s own `\n` replaced by a space) joins them into
        // "é çxyz"; the mark on "çxyz"'s 'y' (byte column 3: `ç` 2,
        // `x` 1) survives onto the joined line's own 'y' (byte column
        // 6: `é` 2, the space 1, `ç` 2, `x` 1).
        let marks =
            moved_local("é\nçxyz\n", &[('a', at(1, 3))], &edit(2, 1, " "));
        assert_eq!(marks.local[&'a'], at(0, 6), "onto 'y', now on one line");
    }

    #[test]
    fn the_synthetic_edit_of_a_reload_moves_marks_by_its_span() {
        // A reload replaces the whole differing middle; a mark past
        // it shifts by the lines the new middle adds.
        let marks = moved_local(
            "one\ntwo\nthree\n",
            &[('a', at(2, 0))],
            &edit(4, 4, "TWO\nAND\n"),
        );
        assert_eq!(marks.local[&'a'], at(3, 0));
    }

    #[test]
    fn an_edit_that_empties_the_text_leaves_one_start() {
        let marks = moved_local("one\n", &[], &edit(0, 4, ""));
        assert_eq!((marks.starts, marks.length), (vec![0], 0));
    }

    #[test]
    fn a_file_mark_past_what_starts_describes_is_left_alone() {
        // A position `starts` (an empty text's own) has no line for:
        // not this edit's to move.
        assert_eq!(
            move_one((&[0], 0), at(3, 2), &Moves::One(&edit(0, 0, "x"))),
            Some(at(3, 2))
        );
    }

    #[test]
    fn a_file_mark_of_this_source_moves_and_one_of_another_does_not() {
        // `shift_files`'s own retain, not `local`'s: a real `files`
        // table, one entry keyed to `source` and one to another Rd,
        // so a no-op there would still pass every other case here.
        let (starts, length) = fresh("a\nb\nc\n");
        let mut marks = Marks { starts, length, ..Marks::default() };
        let source = Rd(1);
        let elsewhere = Rd(2);
        let mut files = BTreeMap::new();
        files.insert('A', (source, at(2, 0)));
        files.insert('B', (elsewhere, at(2, 0)));
        let mut jumps = Vec::new();
        marks.moved(
            &Moves::One(&edit(0, 0, "new\n")),
            &mut files,
            &mut jumps,
            Some(source),
            &mut VecDeque::new(),
        );
        assert_eq!(files[&'A'], (source, at(3, 0)), "shifted with its source");
        assert_eq!(
            files[&'B'],
            (elsewhere, at(2, 0)),
            "another source, untouched"
        );
    }

    #[test]
    fn a_jump_below_an_edit_shifts_and_one_of_another_source_stands() {
        let (starts, length) = fresh("a\nb\nc\n");
        let mut marks = Marks { starts, length, ..Marks::default() };
        let source = Rd(1);
        let elsewhere = Rd(2);
        let mut files = BTreeMap::new();
        let mut jumps = vec![
            Jump { source: Some(source), pos: at(2, 0) },
            Jump { source: Some(elsewhere), pos: at(2, 0) },
        ];
        marks.moved(
            &Moves::One(&edit(0, 0, "new\n")),
            &mut files,
            &mut jumps,
            Some(source),
            &mut VecDeque::new(),
        );
        assert_eq!(jumps[0].pos, at(3, 0), "shifted with its source");
        assert_eq!(jumps[1].pos, at(2, 0), "another source, untouched");
    }

    #[test]
    fn a_jump_on_a_removed_line_goes_to_the_edits_first_line() {
        // Unlike a letter mark (dropped), a jump is relocated, never
        // lost: `dd` of "b" (the jump's own line) lands it where the
        // edit began.
        let (starts, length) = fresh("a\nb\nc\n");
        let mut marks = Marks { starts, length, ..Marks::default() };
        let source = Rd(1);
        let mut files = BTreeMap::new();
        let mut jumps = vec![Jump { source: Some(source), pos: at(1, 0) }];
        marks.moved(
            &Moves::One(&edit(2, 2, "")),
            &mut files,
            &mut jumps,
            Some(source),
            &mut VecDeque::new(),
        );
        assert_eq!(jumps[0].pos, at(1, 0), "the edit's own first line");
    }
}
