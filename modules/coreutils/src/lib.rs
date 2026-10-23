#![no_std]
#![forbid(unsafe_code)]
//! Semantic coreutils commands under the nearest host's bin directory.
//! Each provider takes a surface and typed arguments. File bytes stay
//! bytes; listings, metadata and trees retain their semantic fields until
//! the host requests Show. The kernel operations are the SDK's `ops`.

extern crate alloc;

pub mod bins;
mod format;
mod values;

use bins::{cat, grep, ls, stat, tree};

reovim_sdk::drivers!(Coreutils: stat, ls, tree, cat, grep);
