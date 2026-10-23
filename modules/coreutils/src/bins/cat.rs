//! Concatenate resolved targets as bytes.
//!
//! A target without a byte reader refuses the value. `follow` owns
//! incremental reads and cancellation.

use alloc::vec::Vec;

use reovim_kernel_interface::{Calls, Error, Rd};
use reovim_sdk::cell;
use reovim_sdk::ops;

use crate::Coreutils;

reovim_sdk::declare! {
    api cat ver 1 {
        1 value(request: Request) -> [u8; 1_048_576]: READ;
    }
    record Request { surface: utf8(256), args: Input }
    record Input { targets: [utf8(256); 64] }
}

pub(crate) use cat::{decl, dispatch};

impl cat::Api for Coreutils {
    fn value(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        request: cat::Request,
    ) -> Result<Vec<u8>, Error> {
        let surface = crate::values::surface(ctx, &request.surface)?;
        let cwd = crate::values::cwd(ctx, surface)?;
        let targets = request
            .args
            .targets
            .iter()
            .map(|target| cell::resolve(ctx, cwd, target))
            .collect::<Result<Vec<_>, _>>()?;
        bytes(ctx, &targets)
    }
}

/// The bytes of each target in turn.
fn bytes(ctx: &dyn Calls, targets: &[Rd]) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    for target in targets {
        bytes.extend(ops::bytes(ctx, *target)?);
    }
    Ok(bytes)
}
