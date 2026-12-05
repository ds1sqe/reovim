//! Immutable source facts assembled from the committed View and projection.

use super::{Layout, Projection};
use alloc::vec::Vec;
use reovim_client_api::windows::windows::{Facts, Segment};
use reovim_kernel_interface::Error;

impl Layout {
    pub(crate) fn token_bytes(&self) -> Vec<(usize, usize)> {
        self.facts.borrow().as_ref().map_or_else(Vec::new, |projection| {
            projection
                .rows
                .iter()
                .flatten()
                .filter(|row| row.folded == 0)
                .map(|row| (row.at, row.end))
                .collect()
        })
    }

    pub(crate) fn prepare(&self, projection: Projection) {
        self.facts.replace(Some(projection));
    }
}

impl Projection {
    pub(super) fn facts(&self) -> Result<Facts, Error> {
        let segments = segments(self)?;
        Ok(Facts {
            over: self.view.over,
            generation: self.generation.ok_or(Error::Unsupported)?,
            cursor: self.view.cursor,
            line: crate::as64(
                crate::view_options::line_at(
                    &self.text,
                    crate::at_of(self.view.cursor).saturating_sub(self.origin),
                )
                .saturating_sub(1)
                    + self.first,
            ),
            focused: false,
            indentguides: self.values.indentguides,
            tabstop: self.values.tabstop,
            shiftwidth: self.values.shiftwidth,
            top: crate::as64(self.top + self.origin),
            segments,
        })
    }
}

fn segments(projection: &Projection) -> Result<Vec<Segment>, Error> {
    let mut segments: Vec<Segment> = Vec::new();
    for row in projection.rows.iter().flatten().filter(|r| r.folded == 0) {
        let line = crate::as64(row.line.saturating_sub(1) + projection.first);
        if segments.last().is_some_and(|last| last.line == line) {
            continue;
        }
        if segments.len() == 64 {
            return Err(Error::NoSpace);
        }
        let from = projection.text[..row.at].rfind('\n').map_or(0, |at| at + 1);
        let to = projection.text[from..]
            .find('\n')
            .map_or(projection.text.len(), |at| from + at + 1);
        segments.push(Segment {
            from: crate::as64(from + projection.origin),
            to: crate::as64(to + projection.origin),
            line,
        });
    }
    Ok(segments)
}
