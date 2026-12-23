//! Terminal input on its way to the editor, in the order it was typed.

use std::collections::VecDeque;
use std::time::Duration;

use super::{Editor, Fail, Host, Serve, input::stops, term, wake};

/// Input read from the terminal that the editor has not taken yet.
pub type Ahead = VecDeque<term::Event>;

/// What every frame of one run is drawn with: the last two say what to
/// measure.
pub type Drawing<'a> =
    (&'a Host, &'a Editor, bool, Option<crate::frame_trace::Trace>);

pub fn pending_input(
    ahead: &mut Ahead,
    admit: bool,
    serve: Serve,
) -> Result<Option<term::Event>, Fail> {
    if admit && !ahead.is_empty() {
        return Ok(ahead.pop_front());
    }
    serve(admit)
}

pub fn next_pointer(
    ahead: &mut Ahead,
    admit: bool,
) -> Result<Option<term::Pointer>, Fail> {
    if !admit {
        return Ok(None);
    }
    if ahead.is_empty() {
        ahead.extend(terminal_input(true, 0, None)?);
    }
    let Some(&term::Event::Pointer(point)) = ahead.front() else {
        return Ok(None);
    };
    ahead.pop_front();
    Ok(Some(point))
}

/// A click does nothing while the editor takes no key. The wheel scrolls.
pub fn allowed(
    point: Option<term::Pointer>,
    editor: &Editor,
) -> Option<term::Pointer> {
    point.filter(|point| point.action != 1 || !editor.takes_no_key())
}

pub fn terminal_input(
    admit: bool,
    wait: u64,
    wake: Option<&wake::Receiver>,
) -> Result<Option<term::Event>, reovim_host::Error> {
    if !admit {
        std::thread::sleep(Duration::from_millis(wait.min(2)));
        return Ok(None);
    }
    wake.map_or_else(|| term::poll(wait), |wake| term::poll_woken(wait, wake))
}

/// A Ctrl-C typed during a save, however many keys were typed before
/// it. They go with the save. Without one they wait here for room in
/// the editor's queue, in order.
pub fn save_stop(
    ahead: &mut Ahead,
    editor: &Editor,
) -> Result<Option<term::Event>, Fail> {
    if !editor.stops_waiting() {
        return Ok(None);
    }
    while let Some(event) = term::poll(0)? {
        if stops(&event) {
            ahead.retain(|event| *event == term::Event::Resize);
            return Ok(Some(event));
        }
        ahead.push_back(event);
    }
    Ok(None)
}

/// Drop once what was typed behind a save before its refusal is drawn.
/// A key read after this may answer the refusal, so it runs.
pub fn drop_refused(ahead: &mut Ahead, editor: &Editor) -> Result<(), Fail> {
    if !editor.take_save_refused() {
        return Ok(());
    }
    while let Some(event) = term::poll(0)? {
        ahead.push_back(event);
    }
    let typed = |event: &term::Event| {
        matches!(event, term::Event::Key(_) | term::Event::Paste(_))
    };
    if ahead.iter().any(typed) {
        editor.keys_dropped();
    }
    ahead.retain(|event| *event == term::Event::Resize);
    Ok(())
}
