//! Bounded command output using the Interface process observer values.
//!
//! Poll each pipe independently, then observe retained terminal status.
//! Unlike a retained byte cell, a command stream consumes its output.
//! See `command-stream.md` for ownership, progress and cancellation.

mod codec;

pub use reovim_kernel_interface::process::{Read, Status, Stream};

/// Maximum bytes in one read, shared with the process operation table.
pub const CHUNK: u32 = 65_536;

crate::declare! {
    pub use super::Read;
    pub use super::Status;
    pub use super::Stream;
    /// One owned output observer.
    ///
    /// read consumes at most len bytes and
    /// advances at most one bounded producer turn. Pending is not EOF.
    /// wait observes retained status without advancing work. Exit does not
    /// discard buffered pipe data. len must be 1..=65,536.
    /// progress returns zero or one declared progress source; reading that
    /// source does not drive work. Last observer close cancels and retires.
    api command_stream ver 1 {
        0 read(request: Request) -> Read: READ;
        1 wait() -> Status: READ;
        2 cancel() -> (): WRITE;
        3 progress() -> [Rd; 1]: READ;
    }
    record Request { stream: Stream, len: u32 }
}

pub use command_stream::{Api, Call, Request, decl, dispatch, hash, text};
