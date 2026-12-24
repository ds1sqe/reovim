//! The cells of one source line, made one after another when asked for.
//!
//! A line may be the whole of a large file and a window shows a few
//! cells of it, so no cell of a line is kept: a row knows where in the
//! line it starts and makes its cells again from there.

use super::{Glyph, Origin};
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use reovim_client_api::chrome::view_options::{Blank, Values};
use reovim_client_api::looks::Virtual;
use reovim_sdk::look;

/// Blanks of a line that shows none of them by a sign.
static PLAIN: Blank = Blank { mode: 0, glyph: String::new(), style: 0 };

/// What the cells of a source line are made from.
#[derive(Debug, PartialEq)]
pub(super) struct Line {
    text: Rc<String>,
    from: usize,
    to: usize,
    /// Where the blanks at the end of the line start.
    trail: usize,
    options: Rc<Values>,
    /// Whether a space differs from a letter: it has a sign of its own, or
    /// a row may break behind it.
    signs: bool,
    /// Concealed bytes, in order and apart from each other.
    hidden: Vec<(usize, usize)>,
    /// Text that stands between the cells of the source, in order.
    inline: Vec<Virtual>,
}

/// A place between two cells of a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Place {
    /// The character next in the source, and how many of its cells are
    /// behind this place. The end of the line has a character too, for
    /// its marker.
    pub byte: usize,
    part: usize,
    /// The column of that character in the source alone.
    column: usize,
    /// Cells from the start of the line to here.
    pub cells: usize,
    /// The inline text next, its byte, and the cells of a tab there.
    item: usize,
    item_byte: usize,
    item_part: usize,
}

/// The cells of one character of the source.
enum Group<'a> {
    Letter(char, usize),
    /// A control character by its visible form, in so many cells.
    Control(char, usize),
    Blanks {
        blank: &'a Blank,
        count: usize,
        tab: bool,
        ending: bool,
    },
}

impl Line {
    pub fn new(
        text: &Rc<String>,
        (from, to): (usize, usize),
        options: &Rc<Values>,
    ) -> Self {
        let source = text[from..to].trim_end_matches([' ', '\t', '\r']);
        Self {
            text: text.clone(),
            from,
            to,
            trail: from + source.len(),
            options: options.clone(),
            signs: options.list || options.wrap && options.break_words,
            hidden: Vec::new(),
            inline: Vec::new(),
        }
    }

    pub fn conceal(&mut self, hidden: &[(usize, usize)]) {
        let mut within: Vec<_> = hidden
            .iter()
            .copied()
            .filter(|&(from, to)| {
                from < to && from <= self.to && self.from < to
            })
            .collect();
        within.sort_unstable();
        for (from, to) in within {
            match self.hidden.last_mut() {
                Some(last) if from <= last.1 => last.1 = last.1.max(to),
                _ => self.hidden.push((from, to)),
            }
        }
    }

    pub fn insert(&mut self, items: &[&Virtual]) {
        self.inline = items
            .iter()
            .filter(|item| item.placement == Virtual::COL)
            .map(|item| (*item).clone())
            .collect();
    }

    pub const fn start(&self) -> Place {
        Place {
            byte: self.from,
            part: 0,
            column: 0,
            cells: 0,
            item: 0,
            item_byte: 0,
            item_part: 0,
        }
    }

    pub const fn from(&self, place: Place) -> Walk<'_> {
        Walk { line: self, place }
    }

    fn tabstop(&self) -> usize {
        crate::at_of(self.options.tabstop)
    }

    fn concealed(&self, at: usize) -> bool {
        self.shown_to(at) <= at
    }

    /// Where the next concealed bytes from `at` on start.
    fn shown_to(&self, at: usize) -> usize {
        let next = self.hidden.partition_point(|&(_, to)| to <= at);
        self.hidden.get(next).map_or(usize::MAX, |&(from, _)| from)
    }

    /// The cells at `place` and the columns they take, or `None` behind
    /// the end of the line.
    fn group(&self, place: Place) -> Option<(Group<'_>, usize)> {
        if place.byte >= self.to {
            return (place.byte == self.to).then(|| (self.marker(), 0));
        }
        let c = self.text[place.byte..].chars().next()?;
        let cells = if c == '\t' {
            self.tabstop() - place.column % self.tabstop()
        } else {
            crate::width(c)
        };
        let signs = &self.options.listchars;
        let last = c == '\r' && place.byte + 1 == self.to;
        let blank = match c {
            '\t' => Some(&signs.tab),
            ' ' if place.byte >= self.trail && signs.trail.mode != 0 => {
                Some(&signs.trail)
            }
            ' ' => Some(&signs.space),
            '\r' if last => Some(&signs.crlf),
            _ => None,
        };
        let group = match blank.filter(|_| self.options.list) {
            Some(blank) => Group::Blanks {
                blank,
                count: signed(blank, cells, c == '\t'),
                tab: c == '\t',
                ending: last,
            },
            None if c == '\t' || last => Group::Blanks {
                blank: &PLAIN,
                count: cells,
                tab: true,
                ending: false,
            },
            None if c.is_control() => Group::Control(c, cells),
            None => Group::Letter(c, cells),
        };
        Some((group, cells))
    }

    /// Whether the edge of a row cut a control character at `place`.
    pub fn cut(&self, place: Place) -> bool {
        let c = self.text[place.byte..].chars().next();
        place.part > 0 && c.is_some_and(|c| c.is_control() && c != '\t')
    }

    /// The marker at the end of the line, of no cells when none is shown.
    fn marker(&self) -> Group<'_> {
        let blank = &self.options.listchars.lf;
        let shown = self.options.list
            && blank.mode != 0
            && !self.text[self.from..self.to].ends_with('\r');
        Group::Blanks {
            blank,
            count: if shown { signed(blank, 1, false) } else { 0 },
            tab: false,
            ending: true,
        }
    }
}

/// How many cells show a blank of so many: a sign may have its own.
fn signed(blank: &Blank, cells: usize, tab: bool) -> usize {
    if blank.mode == 1 && !tab { blank.glyph.chars().count() } else { cells }
}

impl Group<'_> {
    const fn count(&self) -> usize {
        match self {
            Self::Letter(..) => 1,
            Self::Control(_, count) | Self::Blanks { count, .. } => *count,
        }
    }

    fn glyph(&self, i: usize, at: usize, column: usize) -> Glyph {
        let plain = Glyph {
            at,
            tab: None,
            c: ' ',
            width: 1,
            meaning: 0,
            attrs: 0,
            blank: true,
            column,
            cell: 0,
            ending: false,
            origin: Origin::Source,
        };
        let (blank, count, tab, ending) = match *self {
            Self::Letter(c, width) => {
                return Glyph { c, width, blank: c.is_whitespace(), ..plain };
            }
            Self::Control(c, _) => {
                let c = crate::visible(c).nth(i).unwrap_or(' ');
                return Glyph { c, blank: false, column: column + i, ..plain };
            }
            Self::Blanks { blank, count, tab, ending } => {
                (blank, count, tab, ending)
            }
        };
        let shown = Glyph {
            meaning: if blank.mode == 0 { 0 } else { blank.style },
            attrs: match blank.mode {
                0 => 0,
                1 => look::DIM,
                _ => look::INVERSE,
            },
            ending,
            ..plain
        };
        if blank.mode == 1 && !tab {
            let c = blank.glyph.chars().nth(i).unwrap_or(' ');
            return Glyph { c, width: crate::width(c), ..shown };
        }
        let edge = |n| u8::try_from(n).unwrap_or(u8::MAX);
        Glyph {
            c: tab_char(blank, i),
            tab: tab.then(|| (edge(i), edge(count - i - 1))),
            column: column + i,
            ..shown
        }
    }
}

fn tab_char(blank: &Blank, i: usize) -> char {
    if blank.mode != 1 {
        return ' ';
    }
    let mut signs = blank.glyph.chars();
    let first = signs.next().unwrap_or(' ');
    if i == 0 { first } else { signs.next().unwrap_or(first) }
}

/// Cells gone over at once.
pub(super) struct Run {
    pub count: usize,
    pub width: usize,
    /// Whether a row may break behind them.
    pub blank: bool,
}

/// The cells of a line from a place on. `cell` counts from the start of
/// the line.
pub(super) struct Walk<'a> {
    line: &'a Line,
    pub place: Place,
}

impl Place {
    /// Go to the character behind this one.
    fn pass(&mut self, line: &Line, cells: usize) {
        let next = line.text[self.byte..line.to].chars().next();
        self.byte += next.map_or(1, char::len_utf8);
        self.column += cells;
        self.part = 0;
    }

    /// Give one cell of an inline text that has `more` for its character.
    const fn inserted(&mut self, c: char, width: usize, more: bool) {
        self.cells += width;
        self.item_part += 1;
        if !more {
            self.item_part = 0;
            self.item_byte += c.len_utf8();
        }
    }
}

/// Go past characters that show no cell, to the cells of the next one.
fn next_shown<'a>(
    line: &'a Line,
    place: &mut Place,
) -> Option<(Group<'a>, usize)> {
    if place.part > 0 {
        return line.group(*place);
    }
    while let Some((group, cells)) = line.group(*place) {
        if group.count() > 0 && !line.concealed(place.byte) {
            return Some((group, cells));
        }
        place.pass(line, cells);
    }
    None
}

/// The next character of the inline text that stands before `at`.
fn next_inline<'a>(
    line: &'a Line,
    place: &mut Place,
    at: usize,
) -> Option<(&'a Virtual, char)> {
    while let Some(item) = line.inline.get(place.item)
        && crate::at_of(item.at) <= at
    {
        if let Some(c) = item.text[place.item_byte..].chars().next() {
            return Some((item, c));
        }
        place.item += 1;
        place.item_byte = 0;
    }
    None
}

/// A cell of the inline text that stands before the source at `at`.
fn inline_cell(line: &Line, place: &mut Place, at: usize) -> Option<Glyph> {
    let (item, c) = next_inline(line, place, at)?;
    let tab = c == '\t';
    let glyph = Glyph {
        at: crate::at_of(item.at),
        tab: None,
        c: if tab { ' ' } else { c },
        width: if tab { 1 } else { crate::width(c) },
        meaning: item.style,
        attrs: 0,
        blank: c.is_whitespace(),
        column: place.cells - place.item_part,
        cell: place.cells,
        ending: false,
        origin: Origin::Inline,
    };
    let more = tab && !(place.cells + 1).is_multiple_of(line.tabstop());
    place.inserted(c, glyph.width, more);
    Some(glyph)
}

impl Walk<'_> {
    /// Go over cells of the source that are of one kind, as far as they
    /// go into `room`, and no more than `most` of them. None are gone over
    /// where the next cell needs a closer look.
    pub fn run(&mut self, most: usize, room: usize) -> Run {
        let line = self.line;
        let byte = self.place.byte;
        let inline = line.inline.get(self.place.item);
        let stop = line
            .to
            .min(line.shown_to(byte))
            .min(inline.map_or(line.to, |item| crate::at_of(item.at)));
        if self.place.part == 0 && byte >= stop {
            return Run { count: 0, width: 0, blank: false };
        }
        if line.text.as_bytes().get(byte) == Some(&b'\t') {
            return self.tab(most.min(room));
        }
        let mut run = Run { count: 0, width: 0, blank: false };
        while self.letters(&mut run, stop, most, room) {}
        self.place.column += run.width;
        self.place.cells += run.width;
        run
    }

    /// The next cells of a tab, each one wide.
    fn tab(&mut self, most: usize) -> Run {
        let stop = self.line.tabstop();
        let columns = stop - self.place.column % stop;
        let cells = self.tab_cells(columns);
        let count = most.min(cells - self.place.part);
        self.place.cells += count;
        self.place.part += count;
        if self.place.part >= cells {
            self.place.pass(self.line, columns);
        }
        Run { count, width: count, blank: true }
    }

    /// Letters of one byte, of which most of a long line is made, and one
    /// of more behind them. Whether there may be more to go over.
    fn letters(
        &mut self,
        run: &mut Run,
        stop: usize,
        most: usize,
        room: usize,
    ) -> bool {
        let (line, place) = (self.line, &mut self.place);
        if place.part > 0 || place.byte >= stop {
            return false;
        }
        let left = (most - run.count).min(room - run.width);
        let end = stop.min(place.byte.saturating_add(left));
        let bytes = &line.text.as_bytes()[place.byte..end];
        let other = |&byte: &u8| {
            !byte.is_ascii_graphic() && (byte != b' ' || line.signs)
        };
        let count = bytes.iter().position(other).unwrap_or(bytes.len());
        place.byte += count;
        run.count += count;
        run.width += count;
        let next = line.text[place.byte..line.to].chars().next();
        // Blanks of one byte and all controls are below.
        let single = |c: &char| *c >= '\u{a0}' && !c.is_whitespace();
        let Some(c) = next.filter(|c| place.byte < stop && single(c)) else {
            return false;
        };
        let width = crate::width(c);
        if run.count >= most || run.width + width > room {
            return false;
        }
        place.byte += c.len_utf8();
        run.count += 1;
        run.width += width;
        true
    }

    /// Cells of the tab here, of `columns` in the source alone: behind
    /// inline text it goes on to the stop that is next there.
    fn tab_cells(&self, columns: usize) -> usize {
        if self.line.inline.is_empty() {
            return columns;
        }
        let start = self.place.cells - self.place.part;
        self.line.tabstop() - start % self.line.tabstop()
    }
}

impl Iterator for Walk<'_> {
    type Item = Glyph;

    fn next(&mut self) -> Option<Glyph> {
        let line = self.line;
        let shown = next_shown(line, &mut self.place);
        let inline = if self.place.part == 0 {
            let at = shown.as_ref().map_or(usize::MAX, |_| self.place.byte);
            inline_cell(line, &mut self.place, at)
        } else {
            None
        };
        if inline.is_some() {
            return inline;
        }
        let (group, columns) = shown?;
        let place = self.place;
        let source = line.text.as_bytes().get(place.byte);
        let count = if source == Some(&b'\t') {
            self.tab_cells(group.count())
        } else {
            group.count()
        };
        let i = place.part.min(group.count() - 1);
        let glyph = Glyph {
            cell: place.cells,
            ..group.glyph(i, place.byte, place.column)
        };
        self.place.cells += glyph.width;
        self.place.part += 1;
        if self.place.part >= count {
            self.place.pass(line, columns);
        }
        Some(glyph)
    }
}
