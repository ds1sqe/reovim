//! No host: every operation is `Unsupported` and the clock stands.

use alloc::string::String;
use alloc::vec::Vec;

use crate::term::Event;
use crate::{Entry, Error, Heap, Stat};

pub const fn capture(_: bool) -> Result<(), Error> {
    Err(Error::Unsupported)
}

pub fn list(_: &str) -> Result<Vec<Entry>, Error> {
    Err(Error::Unsupported)
}

pub fn stat(_: &str) -> Result<Stat, Error> {
    Err(Error::Unsupported)
}

pub fn resolved(_: &str) -> Result<String, Error> {
    Err(Error::Unsupported)
}

pub fn read_all(_: &str) -> Result<Vec<u8>, Error> {
    Err(Error::Unsupported)
}

pub fn read(_: &str, _: u64, _: usize) -> Result<Vec<u8>, Error> {
    Err(Error::Unsupported)
}

pub fn write(_: &str, _: u64, _: &[u8]) -> Result<usize, Error> {
    Err(Error::Unsupported)
}

pub fn append(_: &str, _: &[u8]) -> Result<usize, Error> {
    Err(Error::Unsupported)
}

pub fn replace(_: &str, _: &[u8]) -> Result<(), Error> {
    Err(Error::Unsupported)
}

pub fn create(_: &str) -> Result<(), Error> {
    Err(Error::Unsupported)
}

pub fn mkdir(_: &str) -> Result<(), Error> {
    Err(Error::Unsupported)
}

pub fn remove(_: &str) -> Result<(), Error> {
    Err(Error::Unsupported)
}

pub const fn now() -> u64 {
    0
}

pub const fn monotonic() -> u64 {
    0
}

pub const fn thread_cpu() -> Result<u64, Error> {
    Err(Error::Unsupported)
}

pub const fn monotonic_absolute() -> Result<u64, Error> {
    Err(Error::Unsupported)
}

/// No allocator to count: the three stand at 0.
pub const fn heap() -> Heap {
    Heap { live: 0, peak: 0, allocs: 0 }
}

pub const fn is_tty_out() -> bool {
    false
}

pub const fn catch_interrupt() {}

pub const fn interrupted() -> bool {
    false
}

pub const fn interrupt_again() {}

pub struct Listener;
pub struct Link;

#[derive(Clone)]
pub struct WakeSender;
pub struct WakeReceiver;

pub fn wake_pair() -> Result<(WakeSender, WakeReceiver), Error> {
    Err(Error::Unsupported)
}

impl WakeReceiver {
    pub fn wait(&mut self, _: u64) -> Result<bool, Error> {
        Err(Error::Unsupported)
    }
}

impl WakeSender {
    pub fn notify(&self) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
}

pub fn listen(_: &str) -> Result<Listener, Error> {
    Err(Error::Unsupported)
}

pub fn listen_own(_: &str) -> Result<Listener, Error> {
    Err(Error::Unsupported)
}

pub fn accept(_: &Listener) -> Result<Link, Error> {
    Err(Error::Unsupported)
}

pub fn open(_: &str) -> Result<Link, Error> {
    Err(Error::Unsupported)
}

pub fn send(
    _: &Link,
    _: &[u8],
    _: usize,
) -> Result<(), crate::link::FrameError> {
    Err(Error::Unsupported.into())
}

pub fn recv(_: &Link, _: usize) -> Result<Vec<u8>, crate::link::FrameError> {
    Err(Error::Unsupported.into())
}

pub const fn close(_: Link) {}

pub const fn shutdown(_: &Link) -> Result<(), Error> {
    Err(Error::Unsupported)
}

pub struct Library;

pub fn load(_: &str) -> Result<Library, Error> {
    Err(Error::Unsupported)
}

pub fn symbol(
    _: &Library,
    _: &core::ffi::CStr,
) -> Result<*const core::ffi::c_void, Error> {
    Err(Error::Unsupported)
}

pub fn runtime() -> Result<String, Error> {
    Err(Error::Unsupported)
}

pub fn config() -> Result<String, Error> {
    Err(Error::Unsupported)
}

pub fn host() -> Result<String, Error> {
    Err(Error::Unsupported)
}

pub fn work() -> Result<String, Error> {
    Err(Error::Unsupported)
}

pub const fn is_tty() -> bool {
    false
}

pub fn enter() -> Result<(), Error> {
    Err(Error::Unsupported)
}

pub fn leave() -> Result<(), Error> {
    Err(Error::Unsupported)
}

pub const fn stopped() -> bool {
    false
}

pub const fn asked() -> u64 {
    0
}

pub fn unanswered(_: &str) -> Result<bool, Error> {
    Err(Error::Unsupported)
}

pub fn poll(_: u64) -> Result<Option<Event>, Error> {
    Err(Error::Unsupported)
}

pub fn poll_woken(_: u64, _: &WakeReceiver) -> Result<Option<Event>, Error> {
    Err(Error::Unsupported)
}

pub fn size() -> Result<(u16, u16), Error> {
    Err(Error::Unsupported)
}

pub fn take_dropped_partials() -> Vec<String> {
    Vec::new()
}

pub struct Replacement;

impl Replacement {
    pub const fn partial(&self) -> Option<&str> {
        None
    }

    pub const fn poll(
        &mut self,
    ) -> Option<Result<Stat, crate::fs::StageError>> {
        Some(Err(crate::fs::StageError::Host(Error::Unsupported)))
    }
}

pub fn start_replace(
    _: &str,
    _: Vec<u8>,
    _: crate::fs::Expected,
    _: Option<crate::wake::Sender>,
) -> Result<Replacement, Error> {
    Err(Error::Unsupported)
}

pub fn names(
    _: &str,
    _: usize,
    _: usize,
) -> Result<Vec<String>, crate::fs::NamesError> {
    Err(crate::fs::NamesError::Host(Error::Unsupported))
}

pub fn metadata(_: &str) -> Result<Option<Stat>, Error> {
    Err(Error::Unsupported)
}

pub fn regular(_: &str) -> Result<Option<Stat>, Error> {
    Err(Error::Unsupported)
}

pub struct Source;

impl Source {
    pub fn open(_: &str) -> Result<Self, crate::fs::SourceError> {
        Err(crate::fs::SourceError::Host(Error::Unsupported))
    }

    pub const fn len(&self) -> u64 {
        0
    }

    pub fn read(
        &mut self,
        _: u64,
        _: usize,
    ) -> Result<Vec<u8>, crate::fs::SourceError> {
        Err(crate::fs::SourceError::Host(Error::Unsupported))
    }
}

pub struct Staged;

impl Staged {
    pub const fn partial(&self) -> Option<&str> {
        None
    }

    pub const fn poll(
        &mut self,
    ) -> Option<Result<Stat, crate::fs::StageError>> {
        Some(Err(crate::fs::StageError::Host(Error::Unsupported)))
    }
    pub const fn write(&mut self, _: u64, _: &[u8]) -> Result<bool, Error> {
        Err(Error::Unsupported)
    }
    pub const fn seal(&mut self) -> Result<bool, Error> {
        Err(Error::Unsupported)
    }
}

pub fn start_copy(
    _: &str,
    _: u64,
    _: Option<crate::wake::Sender>,
) -> Result<Staged, Error> {
    Err(Error::Unsupported)
}

pub fn start_new(
    _: &str,
    _: u64,
    _: Option<crate::wake::Sender>,
) -> Result<Staged, Error> {
    Err(Error::Unsupported)
}

pub fn start_staged(
    _: &str,
    _: u64,
    _: crate::fs::Expected,
    _: Option<crate::wake::Sender>,
) -> Result<Staged, Error> {
    Err(Error::Unsupported)
}
