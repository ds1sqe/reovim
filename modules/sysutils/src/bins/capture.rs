//! Render one Screen value as rows, styles and a cursor position.
//!
//! `capture_follow` reuses this renderer for a stream of changed frames.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

use reovim_client_api::{BAR, column, display};
use reovim_kernel_interface::{Calls, Error, Event, Handle, Kind, Rd};
use reovim_sdk::cell::{self, Follow};
use reovim_sdk::{decode, look, ops};

use crate::Sysutils;

reovim_sdk::declare! {
    api capture ver 1 {
        1 value(request: Request) -> utf8(1_048_576): READ;
    }
    record Request { surface: utf8(256), args: Input }
    record Input { target: utf8(256) }
}

pub(crate) use capture::{decl, dispatch};

impl capture::Api for Sysutils {
    fn value(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        request: capture::Request,
    ) -> Result<String, Error> {
        let surface = crate::values::surface(ctx, &request.surface)?;
        let cwd = crate::values::cwd(ctx, surface)?;
        let target = cell::resolve(ctx, cwd, &request.args.target)?;
        String::from_utf8(shown(ctx, target)?).map_err(|_| Error::Invalid)
    }
}

impl crate::Sysutils {
    pub(crate) fn capture_stream(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        cwd: Rd,
        path: &str,
    ) -> Result<Rd, Error> {
        let target = cell::resolve(ctx, cwd, path)?;
        // Watched before the first read, so nothing drawn between the
        // two is missed; a first screen that fails closes it again.
        let h = ops::watch(ctx, target)?;
        let begun = begin(ctx, target).inspect_err(|_| ops::shut(ctx, &[h]));
        let (cursor, first) = begun?;
        let again = Again { h, target, cursor };
        self.following(ctx, rd, first, Box::new(again))
    }
}

/// Where a following run stands once it is watching: the cursor its
/// events are counted from, which leaves the ring's backlog to whoever
/// asked for it, and the screen as it is now.
fn begin(ctx: &dyn Calls, target: Rd) -> Result<(u64, Vec<u8>), Error> {
    let cursor = ops::since(ctx, 0)?.1;
    Ok((cursor, shown(ctx, target)?))
}

/// The screen `target` holds, as a person reads it: one line a row,
/// its trailing spaces cut as a terminal's own capture cuts them, then
/// the status the same way, then `cursor ROW COL SHAPE` last, `rows`
/// telling how many blank rows pad `lines` out between the two.
///
/// A whole read of the cell is one frame, the Client snapshotting it
/// at the read of 0, so no line here is of another frame than its
/// neighbours; `rows` is that same frame's, not one a resize between
/// two reads could disagree with it about.
fn shown(ctx: &dyn Calls, target: Rd) -> Result<Vec<u8>, Error> {
    let screen: display::Screen = decode(&ops::bytes(ctx, target)?)?;
    let text_rows = usize::try_from(screen.rows).unwrap_or(usize::MAX);
    let mut text = String::new();
    for line in &screen.lines {
        text.push_str(painted(line).trim_end_matches(' '));
        text.push('\n');
    }
    for _ in screen.lines.len()..text_rows.saturating_sub(1) {
        text.push('\n');
    }
    if screen.lines.len() < text_rows {
        text.push_str(screen.status.trim_end_matches(' '));
        text.push('\n');
    }
    let shape = if screen.shape == BAR { "bar" } else { "block" };
    let (row, col) = (screen.row, column(&screen));
    let _ = writeln!(text, "cursor {row} {col} {shape}");
    Ok(text.into_bytes())
}

/// `line`'s own text with every run of it in the look it names, no
/// table and no theme: `look::painted` reads the bits, and a look no
/// reader recognizes still prints its own SGR. The trim above cuts
/// trailing spaces off, which a run's own escape never ends in.
fn painted(line: &display::Line) -> String {
    let runs: Vec<(u64, u64, u64)> =
        line.runs.iter().map(|run| (run.from, run.to, run.style)).collect();
    look::painted(&line.text, &runs)
}

/// `f` between reads: the handle that holds the watch, what is
/// watched, and this follower's own place in the Kernel's event ring.
struct Again {
    h: Handle,
    target: Rd,
    cursor: u64,
}

impl Follow for Again {
    fn more(&mut self, ctx: &dyn Calls) -> Result<Option<Vec<u8>>, Error> {
        let (events, cursor) = ops::since(ctx, self.cursor)?;
        self.cursor = cursor;
        let redrawn = |event: &Event| {
            event.kind == Kind::Overflow
                || event.kind == Kind::Modify && event.rd == self.target
        };
        if !events.iter().any(redrawn) {
            return Ok(Some(Vec::new()));
        }
        // However many frames were drawn, what is answered is the one
        // that stands now: a screen is a picture and not a stream.
        shown(ctx, self.target).map(Some)
    }

    fn end(&mut self, ctx: &dyn Calls) {
        ops::shut(ctx, &[self.h]);
    }
}
