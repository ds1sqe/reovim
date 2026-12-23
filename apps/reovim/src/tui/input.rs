//! What the terminal sends, in the order it acts in.

use std::time::{Duration, Instant};

use reovim_client_tui::{Step, Tui};
use reovim_host::term;
use reovim_plugin_vim_host::Editor;

use super::typed::{Ahead, next_pointer, terminal_input};
use crate::Fail;

/// How long one turn takes in what waits, beside the slice of the work.
const TAKING: Duration = Duration::from_millis(8);

/// The events, of at most 32 bytes, that wait before a turn takes one
/// more only: a paste that does not end fills no memory.
const KEPT: usize = 1 << 19;

/// What of `event` acts while long work runs: `<C-c>`, which ends the work
/// and drops what was typed before it, and a resize. Any other event waits
/// in `queued`, in its order, for the work to end; the keys of a macro
/// belong to the window and the text it began in.
pub fn kept(
    queued: &mut Ahead,
    event: Option<term::Event>,
) -> Option<term::Event> {
    match event {
        Some(term::Event::Resize) => event,
        Some(term::Event::Key(term::Key::Ctrl('c'))) => {
            queued.retain(|event| *event == term::Event::Resize);
            event
        }
        event => {
            queued.extend(event);
            None
        }
    }
}

/// What acts of `event` and all that `more` has behind it, so `<C-c>` is
/// not held up by a turn of the wheel or a held key that came before it.
pub fn acting(
    queued: &mut Ahead,
    event: Option<term::Event>,
) -> Result<Option<term::Event>, Fail> {
    acting_of(queued, event, &mut || Ok(terminal_input(true, 0, None)?))
}

pub fn acting_of(
    queued: &mut Ahead,
    mut event: Option<term::Event>,
    more: &mut dyn FnMut() -> Result<Option<term::Event>, Fail>,
) -> Result<Option<term::Event>, Fail> {
    let began = Instant::now();
    while event.is_some() {
        event = kept(queued, event);
        let full = queued.len() >= KEPT || began.elapsed() >= TAKING;
        if event.is_some() || full {
            break;
        }
        event = more()?;
    }
    Ok(event)
}

pub fn pointer_step(
    tui: &mut Tui,
    point: term::Pointer,
    queued: &mut Ahead,
    editor: &Editor,
) -> Result<Step, Fail> {
    let mut next = Some(point);
    for index in 0..4 {
        let Some(point) = next.take() else { break };
        let posted = tui.pointer(pointer_event(point));
        tui.service("pointer input", posted);
        if index < 3 {
            next = next_pointer(queued, editor.input_room())?;
        }
    }
    tui.tick().map_err(Into::into)
}

pub fn pointer_event(
    point: term::Pointer,
) -> reovim_client_api::windows::pointer::Event {
    reovim_client_api::windows::pointer::Event {
        seq: 0,
        when: 0,
        source: reovim_client_api::NONE,
        window: reovim_client_api::NONE,
        mapping: 0,
        row: i64::from(point.row),
        col: i64::from(point.col),
        action: point.action,
        button: point.button,
        modifiers: point.modifiers,
        dy: point.dy.saturating_mul(3),
        dx: point.dx.saturating_mul(3),
        host_momentum: false,
    }
}
