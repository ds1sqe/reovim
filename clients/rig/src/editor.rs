//! What a case over an editor does: open the tui the app opens, type
//! at it in Vim's notation or in keys, and read the frame back.
//!
//! What stays beside the case is its own table, the Plugin it tests.

use std::rc::Rc;

use reovim_client::dev::{self, Clip, Table};
use reovim_client::{Error, Host};
use reovim_client_api::notation::keys;
use reovim_client_api::{BLOCK, Key, display};
use reovim_client_tui::{Frame, Step, Tui};
use reovim_sdk::walk::ROOT;
use reovim_sdk::{cell, ops};

/// A `Screen` of `rows` in all, `lines`' last one its status and the
/// rest its text.
///
/// What a tui writes into `/self/dev/display/0/text` in the step it
/// draws, for a case that has no tui. Its cursor is a block at the
/// origin; a case that means another says so over this one.
#[must_use]
pub fn screen(rows: u64, lines: &[&str]) -> display::Screen {
    let (status, lines) = match lines.split_last() {
        Some((status, lines)) => (*status, lines),
        None => ("", &[][..]),
    };
    display::Screen {
        rows,
        row: 0,
        col: 0,
        shape: BLOCK,
        lines: lines
            .iter()
            .map(|text| display::Line {
                text: String::from(*text),
                runs: Vec::new(),
            })
            .collect(),
        status: String::from(status),
    }
}

/// The tui over `host`, started in `dir` over `file` at `line`, the
/// Plugins it opens being what `table` gives and its machine `clip`.
///
/// # Errors
/// What the boot of `/self/dev` or the first read of its cells said.
pub fn opened(
    host: &Rc<Host>,
    table: Table,
    clip: Clip,
    dir: &str,
    file: Option<&str>,
    line: Option<u64>,
) -> Result<Tui, Error> {
    let dev = dev::boot(host, table, clip, dir, file, line, "")?;
    let plugin = reovim_plugin_minibuffer::boot();
    host.load("minibuffer", plugin.module, plugin.drivers)?;
    Tui::open(host.clone(), dev)
}

/// Every key of `text` in Vim notation; what the last one did.
///
/// # Panics
/// When the notation names no key, or the editor refuses one.
pub fn typed(tui: &mut Tui, text: &str) -> Step {
    let mut step = Step::Same;
    for key in keys(text).unwrap() {
        step = tui.key(key).unwrap();
    }
    step
}

/// Drive a Vim save to its completion frame, retaining queued-key order.
///
/// The first frame must already reflect a started write. Returns a later
/// change or quit; an editor with no write running returns `Step::Same`.
///
/// ```no_run
/// fn finish(tui: &mut reovim_client_tui::Tui) {
///     let _step = reovim_rig::finish_write(tui);
/// }
/// ```
///
/// # Panics
/// When the Client refuses a step or a write has not finished in five seconds.
pub fn finish_write(
    tui: &mut reovim_client_tui::Tui,
) -> reovim_client_tui::Step {
    use reovim_client_tui::Step;
    let deadline =
        std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut step = Step::Same;
    while writing(tui) {
        assert!(std::time::Instant::now() < deadline, "save did not complete");
        step = tui.tick().unwrap();
        if matches!(step, Step::Quit(_)) {
            return step;
        }
        std::thread::yield_now();
    }
    // Layout may step while sizing; collect an exit it already observed.
    let status = status(tui);
    if status == "written" || status.ends_with("   written") {
        return match tui.tick().unwrap() {
            Step::Same => step,
            completed => completed,
        };
    }
    step
}

fn writing(tui: &mut reovim_client_tui::Tui) -> bool {
    let status = status(tui);
    status == "writing" || status.ends_with("   writing")
}

/// Those keys, in order, and what the last one did.
///
/// # Panics
/// When the editor refuses one.
pub fn pressed(tui: &mut Tui, keys: &[Key]) -> Step {
    let mut step = Step::Same;
    for key in keys {
        step = tui.key(*key).unwrap();
    }
    step
}

/// The frame at the size the app always asks for.
///
/// # Panics
/// When the region refuses to draw.
pub fn frame(tui: &mut Tui) -> Frame {
    tui.frame(80, 24).unwrap()
}

/// The rows that frame shows.
///
/// # Panics
/// As [`frame`].
pub fn lines(tui: &mut Tui) -> Vec<String> {
    frame(tui).lines
}

/// The status row of that frame.
///
/// # Panics
/// As [`frame`].
pub fn status(tui: &mut Tui) -> String {
    let mut frame = frame(tui);
    if frame.status.is_empty() && frame.lines.len() == 24 {
        return frame.lines.pop().unwrap();
    }
    frame.status
}

/// What the Plugin itself put in the status row: what follows the name,
/// the position and the revision, which the tui writes before it.
///
/// # Panics
/// As [`frame`], and when the row holds none of that.
pub fn said(tui: &mut Tui) -> String {
    let mut frame = frame(tui);
    if frame.status.is_empty() && frame.lines.len() == 24 {
        return frame.lines.pop().unwrap();
    }
    frame.status.split_once("   ").unwrap().1.into()
}

/// The names `ls` lists under `path`, in the order the tree holds them.
///
/// # Panics
/// When `path` does not resolve, or a child under it has no name.
pub fn listed(host: &Rc<Host>, path: &str) -> Vec<String> {
    let ctx = host.own();
    let rd = cell::resolve(&ctx, ROOT, path).unwrap();
    ops::children(&ctx, rd)
        .unwrap()
        .into_iter()
        .map(|child| ops::info(&ctx, child).unwrap().name.unwrap())
        .collect()
}
