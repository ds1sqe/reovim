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

use crate::disk::DISK_WAIT;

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
/// The scrollbar is off so source geometry matches the nvim fixtures.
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
    let option =
        cell::resolve(&host.own(), dev, "display/0/options/scrollbar")?;
    ops::put(&host.own(), option, b"0\n".to_vec())?;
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

/// Drive Vim save batches to completion through their declared state cell.
///
/// `host` owns the editor's Client. Reads do not advance a job; ticks pump
/// running batches and queued saves, then collect their deferred exit.
/// A failed batch is terminal too, so callers can assert its error. After
/// an observed batch, drain changed frames through queued region switches.
/// No save cell or an initially idle cell returns without stepping.
///
/// ```no_run
/// fn finish(host: &reovim_client::Host, tui: &mut reovim_client_tui::Tui) {
///     let _step = reovim_rig::finish_write(host, tui);
/// }
/// ```
///
/// # Panics
/// On malformed/refused state, a refused step, or a batch unfinished in
/// [`DISK_WAIT`]. A displayed message is never a completion condition.
pub fn finish_write(host: &Host, tui: &mut Tui) -> Step {
    let sequence = save_state(host).map_or(0, |state| state.sequence);
    finish_write_since(host, tui, sequence)
}

/// Complete a write observed since `sequence`, including queued switches.
/// A sequence advanced by the typed keys survives a per-stay idle reset.
///
/// # Panics
/// As [`finish_write`].
pub fn finish_write_since(host: &Host, tui: &mut Tui, sequence: u64) -> Step {
    finish_write_within(host, tui, sequence, DISK_WAIT)
}

/// [`finish_write_since`] with a limit of its own, for the test that a
/// batch which never ends fails.
///
/// # Panics
/// As [`finish_write`], after `limit`.
pub fn finish_write_within(
    host: &Host,
    tui: &mut Tui,
    sequence: u64,
    limit: std::time::Duration,
) -> Step {
    let deadline = std::time::Instant::now() + limit;
    let mut step = Step::Same;
    let mut observed = false;
    let mut quiet = false;
    while let Some(state) = save_state(host) {
        observed |= state.sequence != sequence;
        let finished = match state.phase.as_str() {
            "running" => {
                observed = true;
                false
            }
            "done" | "failed" => {
                observed = true;
                true
            }
            "idle" if !observed => return step,
            "idle" => true,
            phase => panic!("invalid save phase: {phase}"),
        };
        if finished && quiet {
            return step;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "save batch {} did not complete",
            state.sequence
        );
        let next = tui.tick().unwrap();
        if matches!(next, Step::Quit(_)) {
            return next;
        }
        quiet = next == Step::Same;
        if !quiet {
            step = next;
        }
        std::thread::yield_now();
    }
    step
}

/// Read the declared save state without advancing a job or a frame.
///
/// # Panics
/// On a malformed or refused save-state read.
pub fn save_state(host: &Host) -> Option<reovim_client_api::saving::State> {
    let ctx = host.own();
    let rd = match cell::resolve(&ctx, ROOT, "/self/vim/saving") {
        Ok(rd) => rd,
        Err(Error::Invalid | Error::Gone | Error::Closed) => return None,
        Err(error) => panic!("save state lookup failed: {error:?}"),
    };
    Some(reovim_sdk::decode(&ops::bytes(&ctx, rd).unwrap()).unwrap())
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
