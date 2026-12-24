#![cfg_attr(not(feature = "std"), no_std)]
#![forbid(unsafe_code)]
//! What a client test stands on: a Kernel with fs over a directory of
//! its own and text, Clients on it through an in-process `Connection`,
//! a clipboard store a Client takes as its machine's, the one stub
//! Plugin a test gives a region to, what a case over a Driver under
//! `/bin` spells in `bins`, and what a case over an editor spells.
//! For tests only; no product crate links it.

#[cfg(feature = "std")]
pub mod bins;
#[cfg(feature = "std")]
mod disk;
#[cfg(feature = "std")]
mod editor;
#[cfg(feature = "std")]
mod own_time;
#[cfg(feature = "std")]
mod rig;
#[cfg(feature = "std")]
mod save;
#[cfg(feature = "std")]
mod stub;
#[cfg(feature = "std")]
pub use save::SaveSource;
#[cfg(feature = "std")]
pub mod looks;
#[cfg(feature = "std")]
pub mod syntax;

#[cfg(feature = "std")]
pub use disk::{DISK_WAIT, DISK_WAIT_MS};
#[cfg(feature = "std")]
pub use editor::{
    finish_write, finish_write_since, finish_write_within, frame, lines,
    listed, opened, pressed, said, save_state, screen, status, typed,
};
#[cfg(feature = "std")]
pub use own_time::own_time;
pub use reovim_kernel_runtime::Limits;
#[cfg(feature = "std")]
pub use rig::Rig;
#[cfg(feature = "std")]
pub use stub::{Seen, Stub, buffer_over, shown};
