//! Cut the cells of a line into rows, and keep the rows that matter.

use super::cells::{Line, Place, Run};
use super::row::{MARKED, Piece, RowEnd};
use super::{Glyph, Origin, Row};
use alloc::rc::Rc;
use alloc::vec::Vec;
use reovim_client_api::chrome::view_options::Values;

/// The places the rows are asked for, and how far around each they may be
/// looked at. A long line gives no other rows.
#[derive(Clone, Copy, Debug)]
pub struct Near {
    pub cursor: usize,
    pub top: usize,
    /// In steps: rows that each start at a place of the source of their
    /// own. The cells of a tab or an inline text may take many rows, and
    /// they are gone through in one.
    pub reach: usize,
}

impl Near {
    /// For a window of `height` rows, and a way of `delta` rows from it.
    pub fn new(cursor: usize, top: usize, height: usize, delta: u64) -> Self {
        let reach = crate::at_of(delta).saturating_add(height);
        Self { cursor, top, reach: reach.saturating_mul(2).saturating_add(2) }
    }

    const fn holds(&self, row: &Row) -> bool {
        row.at <= self.cursor && self.cursor <= row.end
            || row.at <= self.top && self.top <= row.end
    }
}

/// The rows made so far, without those of a long line that are far from
/// every place.
pub(super) struct Kept {
    pub rows: Vec<Row>,
    near: Near,
    /// How many steps after the last place are still near it.
    left: usize,
    /// Rows before this one stay.
    until: usize,
    /// The rows from here on make so many steps. When they reach as far
    /// as a place may ask, those before them are let go.
    recent: usize,
    steps: usize,
}

impl Kept {
    pub const fn new(near: Near) -> Self {
        let rows = Vec::new();
        Self { rows, near, left: 0, until: 0, recent: 0, steps: 0 }
    }

    /// The rows so far are not in question: a line lets go of its own
    /// only. A place in them may still reach into what comes.
    const fn settle(&mut self) {
        self.until = self.rows.len();
        self.recent = self.until;
        self.steps = 0;
    }

    /// A row that is not cut from a line, such as a closed fold.
    pub fn whole(&mut self, row: Row) {
        self.push(row);
        self.settle();
    }

    fn push(&mut self, row: Row) {
        let step = usize::from(
            row.addressable
                && self.rows.last().is_none_or(|last| last.at != row.at),
        );
        let near = self.near.holds(&row);
        self.rows.push(row);
        if near {
            self.left = self.near.reach;
        }
        if near || self.left > 0 {
            self.left -= step.min(self.left);
            return self.settle();
        }
        self.steps += step;
        if self.steps > self.near.reach {
            self.rows.drain(self.until..self.recent);
            self.recent = self.rows.len();
            self.steps = 0;
        }
    }
}

/// So many cells of a line from a place on, and what they are.
#[derive(Clone, Copy)]
struct Held {
    count: usize,
    width: usize,
    end: Place,
    source: bool,
    inline: bool,
    /// Where the last cell stands, when it is of an inline text.
    last: Option<usize>,
}

impl Held {
    const fn none(at: Place) -> Self {
        Self {
            count: 0,
            width: 0,
            end: at,
            source: false,
            inline: false,
            last: None,
        }
    }

    fn take(&mut self, glyph: &Glyph, end: Place) {
        self.count += 1;
        self.width += glyph.width;
        self.end = end;
        self.source |= glyph.origin == Origin::Source && !glyph.ending;
        self.inline |= glyph.origin == Origin::Inline;
        self.last = (glyph.origin == Origin::Inline).then_some(glyph.at);
    }

    const fn run(&mut self, run: &Run, end: Place) {
        self.count += run.count;
        self.width += run.width;
        self.end = end;
        self.source = true;
        self.last = None;
    }
}

/// A line of the source to cut into rows.
pub(super) struct Source<'a> {
    pub line: Rc<Line>,
    pub at: usize,
    pub end: usize,
    pub number: usize,
    pub width: usize,
    /// Where every row but the first starts.
    pub indent: usize,
    pub options: &'a Values,
}

/// The cells from `start` on that go into `width`, and the one behind.
fn fit(
    source: &Source<'_>,
    start: Place,
    width: usize,
    marks: &mut Vec<Place>,
) -> (Held, Option<Glyph>) {
    let options = source.options;
    let mut held = Held::none(start);
    let mut blank = None;
    let mut walk = source.line.from(start);
    loop {
        if held.count > 0 && held.count.is_multiple_of(MARKED) {
            marks.push(held.end);
        }
        let room = if options.wrap {
            width.saturating_sub(held.width)
        } else {
            usize::MAX
        };
        let most = MARKED - held.count % MARKED;
        let run = walk.run(most, room);
        if run.count > 0 {
            held.run(&run, walk.place);
            blank = run.blank.then_some(held).or(blank);
            continue;
        }
        let Some(glyph) = walk.next() else { return (held, None) };
        let full = options.wrap && held.width + glyph.width > width;
        if full && held.count > 0 {
            let held = blank.filter(|_| options.break_words).unwrap_or(held);
            marks.truncate(held.count / MARKED);
            return (held, source.line.from(held.end).next());
        }
        held.take(&glyph, walk.place);
        if glyph.blank {
            blank = Some(held);
        }
    }
}

/// The first row of a line, or the one that starts with the cell `next`.
fn cut(
    source: &Source<'_>,
    place: Place,
    next: Option<&Glyph>,
) -> (Row, Held, Option<Glyph>) {
    let first = place == source.line.start();
    let next = next.filter(|_| !first);
    let indent = next.map_or(0, |glyph| {
        source.indent.min(source.width.saturating_sub(glyph.width))
    });
    let mut marks = Vec::new();
    let width = source.width - indent;
    let (held, behind) = fit(source, place, width, &mut marks);
    let (stop, ending) = match &behind {
        None => (source.end, RowEnd::Last),
        Some(glyph) if glyph.ending => (glyph.at, RowEnd::BeforeMarker),
        Some(glyph) => (glyph.at, RowEnd::Wrap),
    };
    let at = next.map_or(source.at, |glyph| glyph.at);
    let row = Row {
        indent,
        at,
        end: stop.max(at),
        line: source.number,
        first,
        ending,
        placement: None,
        folded: 0,
        addressable: held.source || behind.is_none() && held.inline,
        inline: held.inline,
        piece: Some(Piece {
            line: source.line.clone(),
            start: place,
            count: held.count,
            width: held.width,
            marks,
        }),
        own: Vec::new(),
        over: Vec::new(),
        padding: Vec::new(),
    };
    (row, held, behind)
}

impl Kept {
    pub fn line(&mut self, source: &Source<'_>) {
        self.settle();
        let start = source.line.start();
        let (mut row, mut held, mut next) = cut(source, start, None);
        let mut any_source = held.source;
        while let Some(glyph) = next {
            self.push(row);
            (row, held, next) = cut(source, held.end, Some(&glyph));
            any_source |= held.source;
        }
        row.addressable |= !any_source;
        let caret = caret_row(source, &mut row, held);
        self.push(row);
        if let Some(row) = caret {
            self.push(row);
        }
    }
}

/// The cursor behind inline text that fills the last row has a row of
/// its own.
fn caret_row(source: &Source<'_>, row: &mut Row, held: Held) -> Option<Row> {
    let at = held.last?;
    if !source.options.wrap || held.width < source.width - row.indent {
        return None;
    }
    row.ending = RowEnd::Wrap;
    row.addressable = held.source;
    let piece = Piece {
        line: source.line.clone(),
        start: held.end,
        count: 0,
        width: 0,
        marks: Vec::new(),
    };
    Some(Row {
        indent: source.indent.min(source.width.saturating_sub(1)),
        at,
        end: at,
        first: false,
        ending: RowEnd::Last,
        addressable: true,
        inline: false,
        piece: Some(piece),
        ..row.clone()
    })
}
