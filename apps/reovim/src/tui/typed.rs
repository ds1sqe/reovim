//! Terminal input on its way to the editor, in the order it was typed.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::{Duration, Instant};

use reovim_client::Fault;

use crate::remote::{LONG, REJOINING, SILENT, SLOW, SLOWLY, leave, turned};

use super::{Editor, Fail, Frame, Host, Serve, Step, input::stops, term, wake};

/// Input read from the terminal that the editor has not taken yet.
pub type Ahead = VecDeque<term::Event>;

/// What was typed while a command waited for the server. It comes after all
/// that was read before.
pub type Behind = Rc<RefCell<Ahead>>;

/// What every frame of one run is drawn with: the last two say what to
/// measure.
pub type Drawing<'a> =
    (&'a Host, &'a Editor, bool, Option<crate::frame_trace::Trace>, &'a Behind);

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

/// Read what is typed now, and whether a Ctrl-C is among it.
fn stop_typed(behind: &mut Ahead) -> bool {
    while let Ok(Some(event)) = term::poll(0) {
        if !stops(&event) {
            behind.push_back(event);
            continue;
        }
        behind.retain(|event| *event == term::Event::Resize);
        return true;
    }
    term::stopped()
}

/// Let a command wait for a silent server until a Ctrl-C is typed. That
/// goes with every key typed before it; the others are answered here.
pub fn command_waits(
    host: &Rc<Host>,
    editor: &Editor,
    attached: bool,
    behind: &Behind,
) {
    if !attached {
        return;
    }
    host.bound_waits();
    let (behind, held) = (behind.clone(), Rc::downgrade(host));
    host.stop_waits(move || stop_typed(&mut behind.borrow_mut()));
    editor.on_command(move |runs| {
        if let Some(host) = held.upgrade() {
            host.commanded(runs);
        }
    });
}

/// How long a silent server leaves the last row to what a key showed.
const READING: Duration = Duration::from_secs(2);

/// What the last row says of the server, over every frame.
#[derive(Default)]
pub struct Said {
    word: Option<String>,
    /// The row has said that the server is silent or slow, and it still is.
    told: bool,
    /// Since when the keys wait for the server.
    waits: Option<Instant>,
    /// The Ctrl-C typed in a row since.
    stops: u8,
    /// Whether a key ran since the last look, and when it last had.
    typed: bool,
    at: Option<Instant>,
}

impl Said {
    pub fn word(&self) -> Option<&str> {
        self.word.as_deref()
    }

    /// Take in what the server sent. Whether the row says something else now.
    pub fn turn(&mut self, host: &Host, editor: &Editor) -> bool {
        turned();
        let fault = host.poll_owned();
        self.hears(host, fault.as_ref(), editor.awaits_model())
    }

    /// Look at the server again. `waits` says whether the keys wait for it.
    /// Whether the row says something else now.
    fn hears(
        &mut self,
        host: &Host,
        fault: Option<&Fault>,
        waits: bool,
    ) -> bool {
        if std::mem::take(&mut self.typed) {
            self.at = Some(Instant::now());
        }
        let silent = Duration::from_nanos(host.unheard()) >= LONG;
        let read = self.at.is_none_or(|at| at.elapsed() >= READING);
        self.waits = waits.then(|| self.waits.unwrap_or_else(Instant::now));
        let slow = self.waits.is_some_and(|from| from.elapsed() >= SLOWLY);
        self.told = slow || silent && (self.told || read);
        if !self.told {
            self.stops = 0;
        }
        let word = match fault {
            Some(Fault::Carrier) if self.told => Some(REJOINING.into()),
            Some(fault) => Some(fault_text(fault)),
            None if silent && read => Some(SILENT.into()),
            None => slow.then(|| SLOW.into()),
        };
        let changed = word != self.word;
        self.word = word;
        changed
    }

    /// The second Ctrl-C in a row ends the editor once the row has said
    /// so. The first one is a key like any other and leaves the row.
    pub fn leaves(&mut self, event: Option<&term::Event>) -> Result<(), Fail> {
        let Some(event) = event else { return Ok(()) };
        if *event == term::Event::Resize {
            return Ok(());
        }
        let stop = self.told && stops(event);
        self.typed = !stop;
        self.stops = u8::from(stop) * (self.stops + 1);
        if self.stops < 2 {
            return Ok(());
        }
        leave();
        Err(Fail::Signal)
    }
}

fn fault_text(fault: &Fault) -> String {
    match fault {
        Fault::Carrier => String::from("reconnecting; local edits kept"),
        Fault::Wire => {
            String::from("invalid connection reply; local edits kept")
        }
        Fault::Kernel(error) => {
            format!("{}; local edits kept", Fault::Kernel(*error))
        }
    }
}

/// Drop once what was typed behind a save before its refusal is drawn.
/// A key read after this may answer the refusal, so it runs.
pub fn drop_refused(
    ahead: &mut Ahead,
    behind: &Behind,
    editor: &Editor,
) -> Result<(), Fail> {
    if !editor.take_save_refused() {
        return Ok(());
    }
    read_typed(ahead, behind)?;
    if ahead.iter().any(typed) {
        editor.keys_dropped();
    }
    ahead.retain(|event| *event == term::Event::Resize);
    Ok(())
}

fn read_typed(ahead: &mut Ahead, behind: &Behind) -> Result<(), Fail> {
    ahead.append(&mut behind.borrow_mut());
    while let Some(event) = term::poll(0)? {
        ahead.push_back(event);
    }
    Ok(())
}

/// Tell the editor what the last row of the painted `frame` says.
pub fn painted(ahead: &Ahead, editor: &Editor, frame: &Frame) {
    // A bar of its own is the last line, and no status row stands below.
    let own = frame.lines.last().filter(|_| frame.status.is_empty());
    let last = own.unwrap_or(&frame.status);
    editor.frame_painted(last, !ahead.iter().any(typed));
}

/// Drop behind a refusal that changes no row: no frame comes to do it
/// before the next key runs.
pub fn drop_unchanged(
    step: Step,
    ahead: &mut Ahead,
    behind: &Behind,
    editor: &Editor,
) -> Result<Step, Fail> {
    if matches!(step, Step::Same) {
        drop_refused(ahead, behind, editor)?;
    }
    Ok(step)
}

const fn typed(event: &term::Event) -> bool {
    matches!(event, term::Event::Key(_) | term::Event::Paste(_))
}

/// Read what was typed before a frame, where that counts: behind a refusal,
/// which drawing can be the one to find, or where a quit in it is to stay
/// for a row that this frame is the first to show.
pub fn read_before(
    ahead: &mut Ahead,
    behind: &Behind,
    editor: &Editor,
) -> Result<(), Fail> {
    drop_refused(ahead, behind, editor)?;
    if editor.row_unpainted() { read_typed(ahead, behind) } else { Ok(()) }
}

#[cfg(test)]
#[path = "said_tests.rs"]
mod said_tests;
