//! Floating cell placement, independent of text and Buffer ownership.

use super::{Geometry, cursor};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use reovim_client_api::windows::{geometry, windows};
use reovim_client_api::{NONE, window};
use reovim_kernel_interface::{Calls, Error, Rd};

pub fn append(
    provider: &Geometry,
    ctx: &dyn Calls,
    tree: &geometry::Tree,
    screen: &(u64, window::Size),
    rectangles: &mut Vec<geometry::Rect>,
) -> Result<(), Error> {
    let current = provider.focused(ctx)?;
    let mut pending = Vec::new();
    for window in provider.windows(ctx)? {
        collect(provider, ctx, tree, current.tab, window, &mut pending)?;
    }
    let order: BTreeMap<_, _> = pending
        .iter()
        .enumerate()
        .map(|(index, request)| (request.window, index))
        .collect();
    let mut areas: BTreeMap<_, _> =
        rectangles.iter().map(|area| (area.window, area.clone())).collect();
    let mut added = Vec::new();
    while !pending.is_empty() {
        let before = pending.len();
        resolve(provider, ctx, screen, &mut pending, &mut areas, &mut added)?;
        if before == pending.len() {
            break;
        }
    }
    // Stable sorting preserves window Resource creation order on z ties.
    added.sort_by_key(|(z, area)| (*z, order[&area.window]));
    rectangles.extend(added.into_iter().map(|(_, area)| area));
    Ok(())
}

fn collect(
    provider: &Geometry,
    ctx: &dyn Calls,
    tree: &geometry::Tree,
    tab: Rd,
    window: Rd,
    pending: &mut Vec<windows::Float>,
) -> Result<(), Error> {
    let facts = provider.manager_call(ctx, |call| call.inspect(window))?;
    if facts.revision != tree.revision {
        return Err(Error::Stale);
    }
    if facts.tab != tab || !facts.floating || facts.over == NONE {
        return Ok(());
    }
    let placement =
        provider.manager_call(ctx, |call| call.placement(window))?;
    if placement.revision != tree.revision {
        return Err(Error::Stale);
    }
    if tree.size.rows <= 1
        && !placement.request.focusable
        && !placement.request.mouse
    {
        return Ok(());
    }
    let places = provider.places(ctx, tree.revision)?;
    if tree.size.cols < 100 && places.is_panel(placement.request.anchor) {
        return Ok(());
    }
    pending.push(placement.request);
    Ok(())
}

fn resolve(
    provider: &Geometry,
    ctx: &dyn Calls,
    screen: &(u64, window::Size),
    pending: &mut Vec<windows::Float>,
    areas: &mut BTreeMap<Rd, geometry::Rect>,
    added: &mut Vec<(u64, geometry::Rect)>,
) -> Result<(), Error> {
    let mut remaining = Vec::new();
    for request in core::mem::take(pending) {
        let Some(anchor) = anchor(provider, ctx, &request, areas, screen.0)?
        else {
            remaining.push(request);
            continue;
        };
        let decoration = crate::floating::decoration(ctx, request.window)?;
        let inset = crate::floating::border(&decoration, &screen.1);
        let area = place(&request, anchor, &screen.1, inset);
        areas.insert(request.window, area.clone());
        added.push((request.z, area));
    }
    *pending = remaining;
    Ok(())
}

fn anchor(
    provider: &Geometry,
    ctx: &dyn Calls,
    request: &windows::Float,
    areas: &BTreeMap<Rd, geometry::Rect>,
    top: u64,
) -> Result<Option<(u64, u64)>, Error> {
    if request.anchor == NONE {
        return Ok(Some((top, 0)));
    }
    let Some(area) = areas.get(&request.anchor) else { return Ok(None) };
    let local = if request.at == 1 {
        let layout = provider.layouts.get(request.anchor);
        cursor::project(ctx, request.anchor, area, layout.as_deref())?
    } else {
        (0, 0)
    };
    Ok(Some((area.row + local.0, area.col + local.1)))
}

pub fn place(
    request: &windows::Float,
    anchor: (u64, u64),
    size: &window::Size,
    inset: u64,
) -> geometry::Rect {
    let cols = request.width.min(size.cols.saturating_sub(2 * inset)).max(1);
    let rows = request.height.min(size.rows.saturating_sub(2 * inset)).max(1);
    let outer_cols = cols + 2 * inset;
    let outer_rows = rows + 2 * inset;
    let row = coordinate(
        anchor.0,
        request.row,
        request.corner >= 2,
        outer_rows,
        size.rows,
    );
    let col = coordinate(
        anchor.1,
        request.col,
        request.corner % 2 == 1,
        outer_cols,
        size.cols,
    );
    geometry::Rect {
        window: request.window,
        row: row + inset,
        col: col + inset,
        rows,
        cols,
    }
}

fn coordinate(
    origin: u64,
    offset: i64,
    far: bool,
    extent: u64,
    limit: u64,
) -> u64 {
    let at = i128::from(origin) + i128::from(offset)
        - i128::from(u64::from(far) * extent);
    u64::try_from(at.max(0))
        .unwrap_or(u64::MAX)
        .min(limit.saturating_sub(extent))
}

#[cfg(test)]
#[path = "floats_tests.rs"]
mod tests;
