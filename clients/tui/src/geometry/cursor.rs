//! Project a fresh passive View with the drawer's existing row builder.

use alloc::string::String;
use alloc::vec::Vec;
use reovim_client_api::chrome::regions;
use reovim_client_api::windows::geometry;
use reovim_client_api::{BAR, NONE, looks, window};
use reovim_kernel_interface::{Calls, Error, Rd, Rights};
use reovim_sdk::{cell, decode, ops};

pub(super) fn project(
    ctx: &dyn Calls,
    window: Rd,
    area: &geometry::Rect,
    layout: Option<&crate::layout::Layout>,
) -> Result<(u64, u64), Error> {
    let view = snapshot(ctx, window)?;
    if view.over == NONE {
        return Ok((0, 0));
    }
    let text =
        String::from_utf8_lossy(&ops::bytes(ctx, view.over)?).into_owned();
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
    );
    let hidden = crate::layout::conceal(ctx, view.over, range)?;
    let rows = crate::rows::build(
        &text,
        columns - gutter,
        &values,
        &hidden,
        cursor,
        range,
    );
    let first = crate::rows::top(
        &rows,
        cursor,
        top,
        height,
        crate::at_of(values.scrolloff),
    );
    let virtuals = virtual_lines(ctx, view.over, &text, range)?;
    let end = rows.len().min(first + height);
    let shift =
        crate::visible_top(&rows[first..end], &virtuals, cursor, height);
    let first = first + shift;
    let on = crate::rows::containing(&rows, cursor);
    let row: usize = rows[first..on]
        .iter()
        .map(|row| 1 + crate::anchored(&virtuals, row).len())
        .sum();
    let block = view.shape != BAR && text[cursor..].starts_with('\t');
    let col = crate::rows::column(&rows[on], cursor, block)
        .min(columns - gutter - 1)
        + gutter;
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

fn virtual_lines(
    ctx: &dyn Calls,
    draft: Rd,
    text: &str,
    range: (usize, usize),
) -> Result<Vec<looks::Virtual>, Error> {
    let Some(name) = ops::info(ctx, draft)?.name else { return Ok(Vec::new()) };
    let range =
        looks::Range { from: crate::as64(range.0), to: crate::as64(range.1) };
    let mut result = Vec::new();
    for home in ops::children(ctx, reovim_client::SELF)? {
        let Some(rd) = crate::serving(ctx, home, &name) else { continue };
        append_lines(ctx, rd, text, &range, &mut result)?;
    }
    result.sort_by_key(|line| (line.at, line.priority));
    Ok(result)
}

fn append_lines(
    mut ctx: &dyn Calls,
    rd: Rd,
    text: &str,
    range: &looks::Range,
    result: &mut Vec<looks::Virtual>,
) -> Result<(), Error> {
    let h = ctx.open(rd, Rights::READ)?;
    let lines = looks::Call(&mut ctx, h).lines(range.clone());
    ops::close(ctx, h)?;
    let lines = match lines {
        Ok(lines) => lines,
        Err(Error::Unsupported) => return Ok(()),
        Err(error) => return Err(error),
    };
    result.extend(
        lines
            .into_iter()
            .filter(|line| crate::valid_virtual(text, range, line))
            .map(|mut line| {
                line.at -= u64::from(
                    line.at == crate::as64(text.len()) && text.ends_with('\n'),
                );
                line
            }),
    );
    Ok(())
}
