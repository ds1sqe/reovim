//! Bounded Plugin messages, addressed by sequence rather than byte offset.
//!
//! ```
//! let _messages = reovim_client_region::messages::Stream::default();
//! ```

use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::{OnceCell, RefCell};

use reovim_client_api::chrome::messages::{self, Message};
use reovim_kernel_interface::{Calls, DriverId, Error, Flags, Kind, Rd};
use reovim_sdk::{Decode, encode};

/// At most 128 messages of 4096 UTF-8 bytes each per Plugin stay.
/// Longer notices end in ` [truncated]`; repeated notices stay distinct.
///
/// ```
/// let _stream = reovim_client_region::messages::Stream::default();
/// ```
#[derive(Default)]
pub struct Stream {
    rd: OnceCell<Rd>,
    ring: RefCell<VecDeque<Message>>,
}

impl Stream {
    /// Register this Plugin's `messages` child with its declaration.
    ///
    /// ```no_run
    /// # use reovim_client_region::messages::Stream;
    /// # use reovim_kernel_interface::{Calls, Error, Rd};
    /// fn start(s: &Stream, c: &dyn Calls, home: Rd) -> Result<Rd, Error> {
    ///     s.start(c, home)
    /// }
    /// ```
    ///
    /// # Errors
    /// Registration/report failure, or Busy if already started.
    pub fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<Rd, Error> {
        self.start_on(ctx, home, DriverId(0))
    }

    /// Register the stream on a Module's selected Driver.
    ///
    /// ```
    /// # use std::rc::Rc;
    /// # use reovim_client_region::messages::Stream;
    /// # use reovim_kernel_interface::{Calls, Driver, DriverId, Error};
    /// # use reovim_kernel_interface::{Module, Rd};
    /// # use reovim_kernel_runtime::{Heap, Kernel, Limits};
    /// struct Notices;
    /// impl Driver for Notices {}
    /// impl Module for Notices {
    ///     fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
    ///         let stream = Stream::default();
    ///         let rd = stream.start_on(ctx, home, DriverId(1))?;
    ///         let child = reovim_sdk::ops::lookup(ctx, home, "messages")?;
    ///         assert_eq!(child, rd);
    ///         let again = stream.start_on(ctx, home, DriverId(1));
    ///         assert_eq!(again, Err(Error::Busy));
    ///         Ok(())
    ///     }
    /// }
    /// let kernel = Kernel::new(|| 0, Heap::default, Limits::default());
    /// let driver: Rc<dyn Driver> = Rc::new(Notices);
    /// kernel.load("notices", Rc::new(Notices), vec![driver; 2]).unwrap();
    /// ```
    ///
    /// # Errors
    /// Registration/report failure, or Busy if already started.
    pub fn start_on(
        &self,
        ctx: &dyn Calls,
        home: Rd,
        driver: DriverId,
    ) -> Result<Rd, Error> {
        if self.rd.get().is_some() {
            return Err(Error::Busy);
        }
        let rd = ctx.register(driver, home, Some("messages"))?;
        ctx.report(rd, Flags::READ, &[messages::decl()]).inspect_err(|_| {
            let _ = ctx.unregister(rd);
        })?;
        self.rd.set(rd).map_err(|_| Error::Busy)?;
        Ok(rd)
    }

    /// Append a notice and announce Modify, including repeated text.
    /// Empty text has no notice. Severity must be a syslog level 0..7.
    ///
    /// ```no_run
    /// # use reovim_client_region::messages::Stream;
    /// # use reovim_kernel_interface::{Calls, Error};
    /// fn warn(s: &Stream, c: &dyn Calls) -> Result<(), Error> {
    ///     s.push(c, 4, "missing parser")
    /// }
    /// ```
    ///
    /// # Errors
    /// Closed before start; Invalid for a bad level; sequence exhaustion
    /// or failure to announce the append.
    pub fn push(
        &self,
        ctx: &dyn Calls,
        level: u8,
        text: &str,
    ) -> Result<(), Error> {
        let rd = *self.rd.get().ok_or(Error::Closed)?;
        if level > 7 {
            return Err(Error::Invalid);
        }
        if text.is_empty() {
            return Ok(());
        }
        self.append(ctx, rd, level, text)
    }

    /// Sequence of the last append, or zero on an empty stream.
    ///
    /// ```
    /// let stream = reovim_client_region::messages::Stream::default();
    /// assert_eq!(stream.sequence(), 0);
    /// ```
    #[must_use]
    pub fn sequence(&self) -> u64 {
        self.ring.borrow().back().map_or(0, |last| last.seq)
    }

    /// Withdraw a notice if still the latest. History keeps the notice.
    ///
    /// ```no_run
    /// # use reovim_client_region::messages::Stream;
    /// # use reovim_kernel_interface::Calls;
    /// fn recovered(s: &Stream, c: &dyn Calls) {
    ///     let seq = s.sequence();
    ///     assert!(s.dismiss(c, seq).is_ok());
    /// }
    /// ```
    ///
    /// # Errors
    /// Closed before start, sequence exhaustion or announcement failure.
    pub fn dismiss(&self, ctx: &dyn Calls, seq: u64) -> Result<(), Error> {
        let rd = *self.rd.get().ok_or(Error::Closed)?;
        if seq != 0 && self.sequence() == seq {
            self.append(ctx, rd, 6, "")?;
        }
        Ok(())
    }

    fn append(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        level: u8,
        text: &str,
    ) -> Result<(), Error> {
        let mut ring = self.ring.borrow_mut();
        let seq = ring.back().map_or(Some(1), |m| m.seq.checked_add(1));
        let seq = seq.ok_or(Error::NoSpace)?;
        ring.push_back(Message { seq, level, text: bounded(text) });
        if ring.len() > 128 {
            ring.pop_front();
        }
        drop(ring);
        ctx.changed(rd, Kind::Modify)
    }

    /// Read complete messages at a sequence, or None for another rd.
    /// A too-small read is Invalid and does not consume a message.
    ///
    /// ```no_run
    /// # use reovim_client_region::messages::Stream;
    /// # use reovim_kernel_interface::Rd;
    /// fn read(s: &Stream, rd: Rd) {
    ///     let _answer = s.read(rd, 1, 65536);
    /// }
    /// ```
    pub fn read(
        &self,
        rd: Rd,
        from: u64,
        len: usize,
    ) -> Option<Result<Vec<u8>, Error>> {
        if self.rd.get() != Some(&rd) {
            return None;
        }
        Some(batch(&self.ring.borrow(), from, len))
    }
}

fn batch(
    ring: &VecDeque<Message>,
    from: u64,
    len: usize,
) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    for entry in ring.iter().filter(|e| e.seq >= from) {
        let next = encode(entry);
        if bytes.len() + next.len() > len {
            break;
        }
        bytes.extend(next);
    }
    if bytes.is_empty() && ring.iter().any(|e| e.seq >= from) {
        return Err(Error::Invalid);
    }
    Ok(bytes)
}

fn bounded(text: &str) -> String {
    if text.len() <= 4096 {
        return text.into();
    }
    let suffix = " [truncated]";
    let mut end = 4096 - suffix.len();
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut text = String::from(&text[..end]);
    text.push_str(suffix);
    text
}

/// Decode a batch of complete messages. Partial or invalid records fail.
///
/// ```
/// assert!(reovim_client_region::messages::parse(&[]).unwrap().is_empty());
/// ```
///
/// # Errors
/// Invalid for incomplete records, oversized text or a bad level.
pub fn parse(bytes: &[u8]) -> Result<Vec<Message>, Error> {
    let mut reader = reovim_kernel_interface::codec::Reader::new(bytes);
    let mut entries = Vec::new();
    while !reader.done() {
        let message = Message::decode(&mut reader).ok_or(Error::Invalid)?;
        if message.level > 7 || message.text.len() > 4096 {
            return Err(Error::Invalid);
        }
        entries.push(message);
    }
    Ok(entries)
}
