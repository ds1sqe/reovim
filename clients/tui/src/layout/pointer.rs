//! Source mapping retained from the frame the user actually saw.

use super::{Layout, String, Vec, values};
use alloc::rc::Rc;
use reovim_client_api::chrome::{regions, rows, view_options};
use reovim_client_api::windows::pointer_rows;
use reovim_client_api::{BAR, draft, window};
use reovim_kernel_interface::{Calls, Error, Rd};
use reovim_sdk::{cell, decode, ops};

pub struct Projection {
    pub stamp: pointer_rows::Stamp,
    pub view: window::View,
    pub size: window::Size,
    pub options: Rd,
    pub values: view_options::Values,
    pub scrollbar: bool,
    pub scrollbar_rd: Rd,
    pub text: Rc<String>,
    pub generation: Option<u64>,
    pub tracked: bool,
    pub utf8: bool,
    pub total: usize,
    pub origin: usize,
    pub first: usize,
    pub gutter: usize,
    pub top: usize,
    pub left: usize,
    pub rows: Vec<Option<crate::rows::Row>>,
    pub folds: crate::folds::Snapshot,
}

// A message can disappear on a count key before its motion uses the
// painted projection. Only the source view fields affect that mapping.
fn same_view_mapping(a: &window::View, b: &window::View) -> bool {
    let window::View { over, top, cursor, shape, spans, status: _ } = a;
    let window::View {
        over: other_over,
        top: other_top,
        cursor: other_cursor,
        shape: other_shape,
        spans: other_spans,
        status: _,
    } = b;
    over == other_over
        && top == other_top
        && cursor == other_cursor
        && shape == other_shape
        && spans == other_spans
}

impl Projection {
    fn same_mapping(&self, other: &Self) -> bool {
        self.stamp.over == other.stamp.over
            && self.stamp.head == other.stamp.head
            && same_view_mapping(&self.view, &other.view)
            && self.generation == other.generation
            && self.size == other.size
            && self.options == other.options
            && self.values == other.values
            && self.scrollbar == other.scrollbar
            && Rc::ptr_eq(&self.text, &other.text)
            && self.gutter == other.gutter
            && self.left == other.left
            && self.top == other.top
            && self.origin == other.origin
            && self.first == other.first
            && self.rows == other.rows
            && self.folds == other.folds
    }

    pub(super) fn validate(
        &self,
        ctx: &dyn Calls,
        window: Rd,
        editing: bool,
    ) -> Result<(), Error> {
        if !self.utf8 {
            return Err(Error::Invalid);
        }
        if self.tracked && self.generation.is_none() {
            return Err(Error::Stale);
        }
        let current = cell::resolve(ctx, window, "current")?;
        let view: window::View = decode(&ops::bytes(ctx, current)?)?;
        let size: window::Size =
            decode(&ops::bytes(ctx, cell::resolve(ctx, window, "size")?)?)?;
        let context: regions::Context =
            decode(&ops::bytes(ctx, cell::resolve(ctx, window, "context")?)?)?;
        let scrollbar = editing
            && crate::view_options::bool_value(&ops::bytes(
                ctx,
                self.scrollbar_rd,
            )?)?;
        if !same_view_mapping(&self.view, &view)
            || self.size != size
            || self.options != context.options
            || self.tracked && self.folds.source != context.folds
            || self.values != values(ctx, context.options)?
            || self.scrollbar != scrollbar
        {
            return Err(Error::Stale);
        }
        self.folds.validate(ctx)?;
        let h =
            ctx.open(self.stamp.over, reovim_kernel_interface::Rights::READ)?;
        let result = super::revision(&mut &*ctx, self.stamp.over, h);
        let generation = self
            .tracked
            .then(|| draft::Call(&mut &*ctx, h).generation())
            .transpose();
        ops::close(ctx, h)?;
        if result? != self.stamp.head || generation? != self.generation {
            return Err(Error::Stale);
        }
        Ok(())
    }

    fn metrics(&self) -> pointer_rows::Metrics {
        let (mut previous, mut visible) = (None, 0);
        for row in self.rows.iter().flatten() {
            visible += u64::from(previous != Some(row.line))
                * crate::as64(row.folded.max(1));
            previous = Some(row.line);
        }
        pointer_rows::Metrics {
            stamp: self.stamp.clone(),
            top: self.rows.iter().flatten().next().map_or(0, |r| {
                crate::as64(r.line.saturating_sub(1) + self.first)
            }),
            visible,
            total: crate::as64(self.total),
        }
    }

    fn width(&self) -> usize {
        crate::view_options::content_columns(
            crate::at_of(self.size.cols),
            self.scrollbar,
        ) - self.gutter
    }

    fn want(&self) -> usize {
        let cursor = crate::at_of(self.view.cursor).saturating_sub(self.origin);
        let on = self
            .rows
            .iter()
            .flatten()
            .rfind(|r| crate::rows::includes(r, cursor));
        let block =
            self.view.shape != BAR && self.text[cursor..].starts_with('\t');
        on.map_or(0, |row| crate::rows::column(row, cursor, block))
    }

    fn hit(&self, row: i64, col: i64) -> Result<rows::Position, Error> {
        let row = usize::try_from(row).map_err(|_| Error::Invalid)?;
        let col = usize::try_from(col).map_err(|_| Error::Invalid)?;
        let cols = crate::view_options::content_columns(
            crate::at_of(self.size.cols),
            self.scrollbar,
        );
        if col >= cols {
            return Err(Error::Invalid);
        }
        // Below the text is its last line, as in nvim.
        let last = || self.rows.iter().flatten().next_back();
        let row = self.rows.get(row).map_or_else(last, Option::as_ref);
        let row = row.ok_or(Error::Invalid)?;
        let width = cols - self.gutter;
        let cursor = crate::at_of(self.view.cursor) - self.origin;
        let span = crate::rows::includes(row, cursor).then(|| {
            row.cursor_span(
                cursor,
                self.view.shape != BAR && self.text[cursor..].starts_with('\t'),
            )
        });
        let clip = if self.values.wrap {
            crate::rows::horizontal::Clip::default()
        } else {
            crate::rows::horizontal::Clip::new(row, self.left, width, span)
        };
        let (cursor, want) = if col < self.gutter {
            (crate::rows::hit(row, 0).ok_or(Error::Invalid)?, 0)
        } else {
            let col = col - self.gutter;
            (clip.hit(row, col, width).ok_or(Error::Invalid)?, clip.left + col)
        };
        Ok(rows::Position {
            cursor: crate::as64(cursor + self.origin),
            top: crate::as64(self.top + self.origin),
            want: crate::as64(want),
        })
    }

    fn moved(
        &self,
        ctx: &dyn Calls,
        layout: &Layout,
        top: usize,
        delta: i64,
    ) -> Result<rows::Position, Error> {
        let window = layout.window;
        let height = crate::at_of(self.size.rows).max(1);
        let margin = crate::at_of(self.values.scrolloff).min(height / 2);
        let count = crate::at_of(delta.unsigned_abs())
            .saturating_add(height)
            .saturating_add(margin);
        let range = crate::folds::surrounding(
            &self.text,
            top,
            count,
            count,
            &self.folds.items,
        );
        let hidden = super::conceal(
            ctx,
            self.stamp.over,
            range,
            window,
            self.origin,
            &self.view.spans,
            Some(layout),
        )?;
        let cols = crate::view_options::content_columns(
            crate::at_of(self.size.cols),
            self.scrollbar,
        );
        let virtuals =
            crate::rows::read(ctx, self.stamp.over, &self.text, range, window)?;
        let cursor = crate::at_of(self.view.cursor).saturating_sub(self.origin);
        let moved = delta.unsigned_abs();
        let rows = crate::rows::build(
            &self.text,
            cols.saturating_sub(self.gutter).max(1),
            &self.values,
            &hidden,
            crate::rows::Near::new(cursor, top, height + margin, moved),
            range,
            (&virtuals, &self.folds.items),
        );
        let reaches_edge = if delta < 0 {
            self.first == 0
        } else {
            let last = rows.last().expect("row mapping contains the cursor");
            self.first + last.line + last.folded.saturating_sub(1) >= self.total
        };
        let from = crate::rows::containing(&rows, top);
        let first = crate::rows::advance(&rows, from, delta, reaches_edge)?;
        let last = first.saturating_add(height - 1).min(rows.len() - 1);
        let low =
            if first == 0 { 0 } else { first.saturating_add(margin).min(last) };
        let high = if last == rows.len() - 1 {
            last
        } else {
            last.saturating_sub(margin).max(low)
        };
        let on = crate::rows::drawn(&rows, cursor);
        let target = on.clamp(low, high);
        let target = crate::rows::source(&rows, target, target >= on);
        let mapped = crate::rows::includes(&rows[on], cursor);
        let want = self.want();
        let from = crate::rows::first_place(&rows, low);
        let lowest = crate::rows::last_place(&rows, high);
        let cursor = if target == on && mapped {
            cursor
        } else {
            crate::rows::position(&rows[target], want).min(lowest).max(from)
        };
        let top = crate::as64(
            crate::rows::top_byte(&self.text, &rows[first]) + self.origin,
        );
        let byte = |at| crate::as64(at + self.origin);
        layout.room.set([top, byte(from), byte(lowest)]);
        Ok(rows::Position {
            cursor: crate::as64(cursor + self.origin),
            top,
            want: crate::as64(want),
        })
    }
}

impl Layout {
    pub(crate) fn painted_metrics(&self) -> Option<pointer_rows::Metrics> {
        self.projection.borrow().as_ref().map(Projection::metrics)
    }

    pub(crate) fn record(
        &self,
        projection: Option<Projection>,
    ) -> Result<(), Error> {
        let Some(mut projection) = projection else {
            self.drawn_cursor.set(None);
            self.projection.borrow_mut().take();
            self.facts.borrow_mut().take();
            return Ok(());
        };
        let same = self
            .projection
            .borrow()
            .as_ref()
            .is_some_and(|old| old.same_mapping(&projection));
        if !same {
            self.mapping
                .set(self.mapping.get().checked_add(1).ok_or(Error::NoSpace)?);
        }
        projection.stamp.mapping = self.mapping.get();
        self.projection.replace(Some(projection));
        Ok(())
    }

    fn projected(
        &self,
        ctx: &dyn Calls,
        stamp: Option<&pointer_rows::Stamp>,
    ) -> Result<core::cell::Ref<'_, Projection>, Error> {
        let projection = core::cell::Ref::filter_map(
            self.projection.borrow(),
            Option::as_ref,
        )
        .map_err(|_| Error::Busy)?;
        if self.left.get() != projection.left
            || stamp.is_some_and(|stamp| stamp != &projection.stamp)
        {
            return Err(Error::Stale);
        }
        projection.validate(ctx, self.window, self.editing.get())?;
        Ok(projection)
    }
}

impl pointer_rows::Api for Layout {
    fn painted(
        &self,
        _: &dyn Calls,
        _: Rd,
    ) -> Result<pointer_rows::Metrics, Error> {
        self.painted_metrics().ok_or(Error::Busy)
    }

    fn pan(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        request: pointer_rows::Pan,
    ) -> Result<rows::Position, Error> {
        let p = self.projected(ctx, Some(&request.stamp))?;
        let mut position = if request.vertical == 0 {
            rows::Position {
                cursor: p.view.cursor,
                top: crate::as64(p.origin + p.top),
                want: crate::as64(p.want()),
            }
        } else {
            p.moved(ctx, self, p.top, request.vertical)?
        };
        if request.align > 2 {
            return Err(Error::Invalid);
        }
        if p.values.wrap {
            return Ok(position);
        }
        let at = crate::at_of(position.cursor) - p.origin;
        let row =
            p.rows.iter().flatten().rfind(|r| crate::rows::includes(r, at));
        let owned;
        let row = if let Some(row) = row {
            row
        } else {
            let range = crate::rows::surrounding(&p.text, at, 0, 0);
            let items = crate::rows::read(
                ctx,
                p.view.over,
                &p.text,
                range,
                self.window,
            )?;
            owned = crate::rows::build(
                &p.text,
                p.width(),
                &p.values,
                &[],
                crate::rows::Near::new(at, at, 1, 0),
                range,
                (&items, &p.folds.items),
            );
            &owned[crate::rows::containing(&owned, at)]
        };
        let tab = p.view.shape != BAR && p.text[at..].starts_with('\t');
        let (left, cursor) = crate::rows::horizontal::pan(
            row,
            at,
            tab,
            p.width(),
            p.left,
            crate::at_of(p.values.side_margin),
            &request,
        );
        position.cursor = crate::as64(cursor + p.origin);
        position.want = crate::as64(crate::rows::column(
            row,
            cursor,
            p.view.shape != BAR && p.text[cursor..].starts_with('\t'),
        ));
        self.left.set(left);
        Ok(position)
    }

    fn facts(
        &self,
        ctx: &dyn Calls,
        _: Rd,
    ) -> Result<reovim_client_api::windows::windows::Facts, Error> {
        let facts = self.facts.borrow();
        let projection = facts.as_ref().ok_or(Error::Busy)?;
        projection.validate(ctx, self.window, self.editing.get())?;
        projection.facts()
    }

    fn fold(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        request: pointer_rows::Hit,
    ) -> Result<reovim_client_api::folds::Closed, Error> {
        let projection = self.projected(ctx, Some(&request.stamp))?;
        let col = usize::try_from(request.col).map_err(|_| Error::Invalid)?;
        let row = usize::try_from(request.row).map_err(|_| Error::Invalid)?;
        let width = crate::view_options::fold_width(
            &projection.values,
            crate::view_options::content_columns(
                crate::at_of(projection.size.cols),
                projection.scrollbar,
            ),
        );
        let row = projection
            .rows
            .get(row)
            .and_then(Option::as_ref)
            .ok_or(Error::Unsupported)?;
        crate::folds::column_cell(&projection.folds, row, col, width)
            .1
            .cloned()
            .ok_or(Error::Unsupported)
    }

    fn hit(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        request: pointer_rows::Hit,
    ) -> Result<rows::Position, Error> {
        self.projected(ctx, Some(&request.stamp))?.hit(request.row, request.col)
    }

    fn scroll(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        request: pointer_rows::Scroll,
    ) -> Result<rows::Position, Error> {
        let projection = self.projected(ctx, Some(&request.stamp))?;
        projection.moved(ctx, self, projection.top, request.delta)
    }

    fn seek(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        request: pointer_rows::Seek,
    ) -> Result<rows::Position, Error> {
        let projection = self.projected(ctx, Some(&request.stamp))?;
        let row =
            crate::at_of(request.row).min(projection.total.saturating_sub(1));
        let top =
            projection.text.split_inclusive('\n').take(row).map(str::len).sum();
        projection.moved(ctx, self, top, 0)
    }

    fn settle(
        &self,
        _: &dyn Calls,
        _: Rd,
        top: u64,
    ) -> Result<pointer_rows::Room, Error> {
        self.focused_top.set(crate::at_of(top));
        // Any other top the View has next was asked for after this one.
        self.hint.set((self.hint.get().0, top));
        let [scrolled, from, till] = self.room.get();
        // Of a top from elsewhere only what is above is known to be hidden.
        Ok(if scrolled == top {
            pointer_rows::Room { from, till }
        } else {
            pointer_rows::Room { from: top, till: u64::MAX }
        })
    }

    fn metrics(
        &self,
        ctx: &dyn Calls,
        _: Rd,
    ) -> Result<pointer_rows::Metrics, Error> {
        Ok(self.projected(ctx, None)?.metrics())
    }
}
