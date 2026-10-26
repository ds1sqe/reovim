//! Bounded fixed-row text for drawing, retaining global source coordinates.

use alloc::string::String;
use reovim_client_api::window;
use reovim_kernel_interface::{Calls, Error, Handle};
use reovim_text_api::pages;

const WINDOW_BYTES: u64 = 8 << 20;

pub struct Window {
    pub origin: usize,
    pub first: usize,
    pub rows: usize,
    pub total: usize,
    pub generation: u64,
    pub stride: usize,
}

pub fn needed(
    held: &Window,
    shape: &pages::Shape,
    view: &window::View,
    height: usize,
) -> bool {
    let first = view.top / u64::from(shape.stride.max(1));
    let last = first.saturating_add(height as u64).min(shape.rows);
    shape.generation != held.generation
        || shape.rows != held.total as u64
        || u64::from(shape.stride) != held.stride as u64
        || first < held.first as u64
        || last > (held.first + held.rows) as u64
        || view.cursor < held.origin as u64
        || view.cursor >= (held.origin + held.rows * held.stride) as u64
            && view.cursor != shape.length
}

pub fn read(
    mut ctx: &dyn Calls,
    h: Handle,
    view: &window::View,
    height: usize,
) -> Result<(Window, String), Error> {
    let shape = pages::Call(&mut ctx, h).snapshot()?;
    if shape.stride == 0 || shape.generation == 0 {
        return Err(Error::Invalid);
    }
    let stride = usize::try_from(shape.stride).map_err(|_| Error::NoSpace)?;
    let total = usize::try_from(shape.rows).map_err(|_| Error::NoSpace)?;
    let maximum = usize::try_from(WINDOW_BYTES / u64::from(shape.stride))
        .map_err(|_| Error::NoSpace)?;
    if height.min(total) > maximum {
        return Err(Error::NoSpace);
    }
    let cursor = usize::try_from(view.cursor).map_err(|_| Error::NoSpace)?;
    let top = usize::try_from(view.top).map_err(|_| Error::NoSpace)?;
    let count = height
        .saturating_mul(2)
        .saturating_add(128)
        .max(256)
        .min(maximum)
        .min(total);
    let first = (top / stride)
        .min(cursor / stride)
        .saturating_sub(64)
        .min(total.saturating_sub(count));
    let origin = first.checked_mul(stride).ok_or(Error::NoSpace)?;
    let mut text = String::new();
    let mut next = first;
    while next < first + count {
        let count = (first + count - next).min(256).min(65_536 / stride);
        if count == 0 {
            return Err(Error::NoSpace);
        }
        let page = pages::Page {
            expected: shape.generation,
            first: next as u64,
            count: u32::try_from(count).map_err(|_| Error::NoSpace)?,
        };
        let window = pages::Call(&mut ctx, h).read(page)?;
        if window.generation != shape.generation
            || window.first != next as u64
            || window.text.len() != count * stride
        {
            return Err(Error::Stale);
        }
        text.push_str(&window.text);
        next += count;
    }
    if pages::Call(&mut ctx, h).snapshot()? != shape {
        return Err(Error::Stale);
    }
    Ok((
        Window {
            origin,
            first,
            rows: count,
            total,
            generation: shape.generation,
            stride,
        },
        text,
    ))
}
