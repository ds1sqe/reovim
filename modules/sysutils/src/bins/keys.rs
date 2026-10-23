//! Parse key notation and write every key code in one keyboard operation.
//!
//! The target resolves from the requesting surface's cwd.

use alloc::vec::Vec;

use reovim_client_api::notation;
use reovim_kernel_interface::{Calls, Error, Rd};
use reovim_sdk::{cell, ops};

use crate::Sysutils;

reovim_sdk::declare! {
    api keys ver 1 {
        1 value(request: Request) -> (): READ;
    }
    record Request { surface: utf8(256), args: Input }
    record Input { target: utf8(256), notation: utf8(1024) }
}

pub(crate) use keys::{decl, dispatch};

impl keys::Api for Sysutils {
    fn value(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        request: keys::Request,
    ) -> Result<(), Error> {
        let surface = crate::values::surface(ctx, &request.surface)?;
        let cwd = crate::values::cwd(ctx, surface)?;
        send(ctx, cwd, &request.args)
    }
}

fn send(ctx: &dyn Calls, cwd: Rd, args: &keys::Input) -> Result<(), Error> {
    let target = cell::resolve(ctx, cwd, &args.target)?;
    let named = notation::keys(&args.notation).ok_or(Error::Invalid)?;
    let mut codes = Vec::with_capacity(named.len() * 8);
    for key in named {
        codes.extend(key.code().to_le_bytes());
    }
    ops::put(ctx, target, codes).map(|_| ())
}
