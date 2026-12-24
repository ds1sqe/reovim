//! The bytes between the two marks of a paste.

use alloc::vec::Vec;
use std::time::{Duration, Instant};

use super::{Event, Paste};
use crate::term::{PASTE, Refused};

const END: &[u8] = b"\x1b[201~";

/// Ctrl-C alone, as a plain terminal sends it and as one that tells all
/// keys apart does.
const CTRL_C: [&[u8]; 2] = [b"\x03", b"\x1b[99;5u"];

/// A terminal sends a paste in one go. After a pause this long, what comes
/// by itself is a person's.
const PAUSE: Duration = Duration::from_millis(500);

/// The most bytes one key takes.
const ONE_KEY: usize = 16;

pub struct Pasting {
    pub(super) bytes: Vec<u8>,
    /// The text is of no use any more: too long, or given up. What still
    /// comes of it goes nowhere.
    lost: Option<Lost>,
    last: Instant,
}

#[derive(Clone, Copy, PartialEq)]
enum Lost {
    Long,
    GivenUp,
}

/// What [`Pasting::take`] made of some bytes.
pub struct Taken<'a> {
    pub event: Option<Event>,
    pub rest: &'a [u8],
    pub over: bool,
}

impl Pasting {
    pub const fn new(at: Instant) -> Self {
        Self { bytes: Vec::new(), lost: None, last: at }
    }

    /// Take what `bytes`, read in one go, have of the paste.
    ///
    /// A paste whose end never comes would keep every key for itself.
    /// Ctrl-C after a pause gives it up, and after one more pause a key is
    /// a key again: the rest of a slow paste is dropped, not typed.
    pub fn take<'a>(&mut self, bytes: &'a [u8], at: Instant) -> Taken<'a> {
        let paused = at.saturating_duration_since(self.last) >= PAUSE;
        self.last = at;
        let given_up = self.lost == Some(Lost::GivenUp);
        if paused && given_up && bytes.len() <= ONE_KEY {
            return Taken { event: None, rest: bytes, over: true };
        }
        if paused && CTRL_C.contains(&bytes) {
            self.bytes = Vec::new();
            self.lost = Some(Lost::GivenUp);
            let event = Some(Event::Paste(Paste::refused(Refused::GivenUp)));
            return Taken { event, rest: &[], over: false };
        }
        // The mark may have begun in the bytes before these.
        let from = self.bytes.len().saturating_sub(END.len() - 1);
        let before = self.bytes.len();
        self.bytes.extend_from_slice(bytes);
        let mark = self.bytes[from..]
            .windows(END.len())
            .position(|bytes| bytes == END);
        let Some(mark) = mark else {
            self.shortened();
            return Taken { event: None, rest: &[], over: false };
        };
        let rest = &bytes[from + mark + END.len() - before..];
        self.bytes.truncate(from + mark);
        let event = match self.lost {
            Some(Lost::GivenUp) => None,
            Some(Lost::Long) => {
                Some(Event::Paste(Paste::refused(Refused::Long)))
            }
            None => {
                Some(Event::Paste(Paste::new(core::mem::take(&mut self.bytes))))
            }
        };
        Taken { event, rest, over: true }
    }

    /// Of a text that is lost keep only what may begin the end mark.
    fn shortened(&mut self) {
        if self.bytes.len() > PASTE + END.len() {
            self.lost.get_or_insert(Lost::Long);
        }
        if self.lost.is_some() {
            let spare = self.bytes.len().saturating_sub(END.len() - 1);
            self.bytes.drain(..spare);
            self.bytes.shrink_to(END.len());
        }
    }
}
