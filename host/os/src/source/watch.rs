//! What the kernel says happened to one open file.
//!
//! A new mode, owner, name or attribute moves a file's change time just as
//! a write does. The events of the file tell them apart. A write through a
//! mapping has none of its own.

use std::fs::File;

/// The gravest thing said since the last look, in rising order.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub enum Told {
    Nothing,
    /// Only what surrounds the bytes: mode, owner, names, times.
    Attributes,
    /// A program that could write has closed the file, and may have written
    /// through a mapping.
    Closed,
    Written,
}

impl Told {
    /// Whether a file of the same size and modified time still has its
    /// bytes, with its change time `changed` or its name `moved`.
    pub const fn keeps(self, changed: bool, moved: bool) -> bool {
        match self {
            Self::Nothing => !changed || moved,
            Self::Attributes => true,
            Self::Closed => !changed,
            Self::Written => false,
        }
    }
}

#[cfg(target_os = "linux")]
mod native {
    use super::{File, Told};
    use core::mem::MaybeUninit;
    use rustix::fd::{AsRawFd as _, OwnedFd};
    use rustix::fs::inotify::{self, CreateFlags, ReadFlags, WatchFlags};

    pub struct Watch(OwnedFd);

    impl Watch {
        /// `None` where the system gives no events; the times alone then
        /// tell a change.
        pub fn start(file: &File) -> Option<Self> {
            let flags = CreateFlags::NONBLOCK | CreateFlags::CLOEXEC;
            let queue = inotify::init(flags).ok()?;
            // The descriptor itself: its path may lead elsewhere by now.
            let path = alloc::format!("/proc/self/fd/{}", file.as_raw_fd());
            let events = WatchFlags::MODIFY
                | WatchFlags::ATTRIB
                | WatchFlags::CLOSE_WRITE
                | WatchFlags::MOVE_SELF;
            inotify::add_watch(&queue, path, events).ok()?;
            Some(Self(queue))
        }

        /// Everything said since the last look.
        pub fn take(&mut self) -> Told {
            let mut room = [MaybeUninit::uninit(); 4096];
            let mut events = inotify::Reader::new(&self.0, &mut room);
            core::iter::from_fn(|| Some(events.next().ok()?.events()))
                .map(hear)
                .max()
                .unwrap_or(Told::Nothing)
        }

        /// As [`take`](Self::take), waiting for a first event. The kernel
        /// moves the times of a file a moment before it says why.
        pub fn wait(&mut self) -> Told {
            let queue = self.0.as_raw_fd();
            let _ = crate::backend::tty::ready(queue, 100, None);
            self.take()
        }
    }

    pub(super) fn hear(event: ReadFlags) -> Told {
        if event.intersects(ReadFlags::MODIFY | ReadFlags::QUEUE_OVERFLOW) {
            return Told::Written;
        }
        if event.intersects(ReadFlags::ATTRIB | ReadFlags::MOVE_SELF) {
            return Told::Attributes;
        }
        if event.contains(ReadFlags::CLOSE_WRITE) {
            return Told::Closed;
        }
        Told::Nothing
    }
}

#[cfg(not(target_os = "linux"))]
mod native {
    use super::{File, Told};

    pub struct Watch;

    impl Watch {
        pub const fn start(_: &File) -> Option<Self> {
            None
        }

        pub const fn take(&mut self) -> Told {
            Told::Nothing
        }

        pub const fn wait(&mut self) -> Told {
            Told::Nothing
        }
    }
}

pub use native::Watch;

#[cfg(all(test, target_os = "linux"))]
#[path = "watch_tests.rs"]
mod tests;
