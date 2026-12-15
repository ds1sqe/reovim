//! Measure the complete row, even when horizontal scrolling clips it.
use super::{Layout, Projection, Rd};
use crate::{as64, at_of, rows};
use core::ops::Range;

impl crate::Tui {
    // Chrome or background work may request a frame on every tick.
    // Only wait for that frame if the focused text needs a fresh measurement.
    pub(crate) fn zoom_current(&self) -> bool {
        let Some(view) = &self.pane.shown else { return false };
        let Some(laid) = &self.laid else { return false };
        let options = &self.pane.options;
        let layout = &self.pane.layout;
        layout.projection.borrow().as_ref().is_some_and(|p| {
            p.view.over == view.over
                && p.view.cursor == view.cursor
                && alloc::rc::Rc::ptr_eq(&p.text, &laid.text)
                && p.origin == self.origin()
                && p.values == options.values
                && p.scrollbar == (options.scrollbar && layout.editing.get())
        })
    }

    pub(crate) fn zoom_subject(&self) -> Option<(Rd, Rd, usize)> {
        let view = self.pane.shown.as_ref()?;
        let text = self.text();
        let cursor = crate::boundary(text, self.local_at(view.cursor));
        let at = text[..cursor].rfind('\n').map_or(0, |n| n + 1);
        let start = table(text, at, &self.pane.name).map_or(at, |r| r.start);
        Some((self.pane.window, view.over, self.origin() + start))
    }
}

impl Layout {
    pub(crate) fn painted_stamp(&self) -> Option<(Rd, u64, u64)> {
        let projection = self.projection.borrow();
        let p = projection.as_ref()?;
        Some((p.stamp.over, p.view.cursor, p.stamp.mapping))
    }

    pub(crate) fn text_width(&self, name: &str) -> Option<(usize, u64)> {
        let projection = self.projection.borrow();
        let p = projection.as_ref()?;
        let cursor = at_of(p.view.cursor).saturating_sub(p.origin);
        let row =
            p.rows.iter().flatten().rfind(|row| rows::includes(row, cursor))?;
        let (at, width) = if row.folded == 0
            && let Some(range) = table(&p.text, row.at, name)
        {
            (range.start, table_width(p, range))
        } else {
            (row.at, row.extent())
        };
        let extra = p.gutter + usize::from(p.scrollbar);
        Some((p.origin + at, as64(width + extra)))
    }
}

fn table_width(p: &Projection, range: Range<usize>) -> usize {
    let mut at = range.start;
    let mut visible =
        p.rows.iter().flatten().filter(|r| r.placement.is_none()).peekable();
    let mut width = 0;
    for line in p.text[range].split_terminator('\n') {
        while visible.peek().is_some_and(|r| r.at < at) {
            visible.next();
        }
        let extent = visible.peek().filter(|r| r.at == at).map_or_else(
            || rows::source_width(line, &p.values),
            |row| row.extent(),
        );
        width = width.max(extent);
        at += line.len() + 1;
    }
    width
}

fn table(text: &str, at: usize, name: &str) -> Option<Range<usize>> {
    let line = text[at..].lines().next()?;
    if !reovim_client_api::reference::markdown(name) || !line.contains('|') {
        return None;
    }
    let mut start = at;
    for prior in
        text[..at].rsplit_terminator('\n').take_while(|l| l.contains('|'))
    {
        start -= prior.len() + 1;
    }
    let mut lines =
        text[start..].split_terminator('\n').take_while(|l| l.contains('|'));
    let header = lines.next()?;
    let divider = lines.next()?;
    let cells = |s: &str| s.trim().trim_matches('|').split('|').count();
    if cells(header) != cells(divider)
        || !divider.trim().trim_matches('|').split('|').all(separator)
    {
        return None;
    }
    let end = lines
        .fold(start + header.len() + divider.len() + 2, |n, l| n + l.len() + 1);
    Some(start..end.min(text.len()))
}

fn separator(cell: &str) -> bool {
    let dashes = cell.trim().trim_start_matches(':').trim_end_matches(':');
    !dashes.is_empty() && dashes.bytes().all(|c| c == b'-')
}
