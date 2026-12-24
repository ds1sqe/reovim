//! Project a fresh passive View with the drawer's existing row builder.

use alloc::rc::Rc;
use alloc::string::String;
use reovim_client_api::chrome::regions;
use reovim_client_api::windows::geometry;
use reovim_client_api::{BAR, NONE, window};
use reovim_kernel_interface::{Calls, Error, Rd, Rights};
use reovim_sdk::{cell, decode, ops};

pub(super) fn project(
    ctx: &dyn Calls,
    window: Rd,
    area: &geometry::Rect,
    layout: Option<&crate::layout::Layout>,
) -> Result<(u64, u64), Error> {
    let drawn = layout.and_then(|layout| layout.drawn_cursor.get());
    if let Some(cursor) = drawn
        && layout.is_some_and(|layout| layout.local.get())
    {
        return Ok(cursor);
    }
    match read(ctx, window, area, layout) {
        // Rows of a large file that are not loaded wait for edits that are
        // not sent. The cursor is where the last frame has it.
        Err(Error::Busy) => Ok(drawn.unwrap_or_default()),
        cursor => cursor,
    }
}

fn read(
    ctx: &dyn Calls,
    window: Rd,
    area: &geometry::Rect,
    layout: Option<&crate::layout::Layout>,
) -> Result<(u64, u64), Error> {
    let view = snapshot(ctx, window)?;
    if view.over == NONE {
        return Ok((0, 0));
    }
    let bytes = ops::bytes(ctx, view.over)?;
    let utf8 = core::str::from_utf8(&bytes).ok();
    let text = Rc::new(String::from_utf8_lossy(&bytes).into_owned());
    let context: regions::Context =
        decode(&ops::bytes(ctx, cell::resolve(ctx, window, "context")?)?)?;
    let values = crate::layout::values(ctx, context.options)?;
    let columns = crate::view_options::content_columns(
        crate::at_of(area.cols).max(1),
        layout.is_none_or(|layout| layout.editing.get())
            && crate::view_options::scrollbar(ctx)?,
    );
    let gutter = crate::view_options::gutter_width(
        &values,
        crate::view_options::line_count(&text),
        columns,
        layout.is_some_and(|layout| layout.signs.get()),
    );
    let head = if utf8.is_none()
        || context.folds == NONE
        || !ops::info(ctx, view.over)?
            .apis
            .contains(&reovim_client_api::draft::hash())
    {
        0
    } else {
        let h = ctx.open(view.over, reovim_kernel_interface::Rights::READ)?;
        let answer = crate::layout::revision(&mut &*ctx, view.over, h);
        ops::close(ctx, h)?;
        answer?
    };
    let folds = crate::folds::read(ctx, window, view.over, head, utf8)?;
    let height = crate::at_of(area.rows).max(1);
    let cursor = crate::boundary(&text, crate::at_of(view.cursor));
    let top = layout
        .map_or_else(|| crate::at_of(view.top), |layout| layout.initial(&view));
    let margin = crate::at_of(values.scrolloff).min(height / 2);
    let range = crate::presentation::source_range(
        &text,
        top,
        cursor,
        height * 2,
        margin,
        &folds.items,
    );
    let hidden = crate::layout::conceal(
        ctx,
        view.over,
        range,
        window,
        0,
        &view.spans,
        layout,
    )?;
    let virtuals = crate::rows::read(ctx, view.over, &text, range, window)?;
    let rows = crate::rows::build(
        &text,
        columns - gutter,
        &values,
        &hidden,
        crate::rows::Near::new(cursor, top, height, 0),
        range,
        (&virtuals, &folds.items),
    );
    let first = crate::rows::top(
        &rows,
        cursor,
        top,
        height,
        crate::at_of(values.scrolloff),
    );
    let on = crate::rows::containing(&rows, cursor);
    let row = on.saturating_sub(first);
    let block = view.shape != BAR && text[cursor..].starts_with('\t');
    let span = rows[on].cursor_span(cursor, block);
    let width = columns - gutter;
    let left = if values.wrap {
        0
    } else {
        crate::rows::horizontal::follow(
            &rows[on],
            span,
            layout.map_or(0, |l| l.left.get()),
            width,
            crate::at_of(values.side_margin),
        )
    };
    let col = span.0.saturating_sub(left).min(width - 1) + gutter;
    Ok((crate::as64(row.min(height - 1)), crate::as64(col)))
}

fn snapshot(ctx: &dyn Calls, window: Rd) -> Result<window::View, Error> {
    let current = cell::resolve(ctx, window, "current")?;
    let manager = cell::resolve(ctx, reovim_client::SELF, "dev/windows")?;
    let h = ctx.open(manager, Rights::READ)?;
    let mut calls = ctx;
    let source = reovim_client_api::windows::windows::Call(&mut calls, h)
        .inspect(window);
    ops::close(ctx, h)?;
    let source = source?.view;
    if source == NONE {
        return decode(&ops::bytes(ctx, current)?);
    }
    let parent = ops::parent(ctx, source)?;
    match ops::lookup(ctx, parent, "snapshot") {
        Ok(rd) => decode(&ops::bytes(ctx, rd)?),
        Err(Error::Invalid) => decode(&ops::bytes(ctx, current)?),
        Err(error) => Err(error),
    }
}
