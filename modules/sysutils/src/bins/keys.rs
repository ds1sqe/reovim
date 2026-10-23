//! `keys`, a Driver under `/bin`: its declaration and its run. The
//! slots it is served through are the crate's.
//!
//! One run parses the notation and writes every code it names into a
//! keyboard cell in one op, so a line typed into another Client costs
//! that Client one tick. Its output cell holds nothing, a run that says
//! nothing answering nothing.

use alloc::vec::Vec;

use reovim_client_api::notation;
use reovim_kernel_interface::{Calls, Error, Rd};
use reovim_sdk::{cell, ops};

use crate::Sysutils;

reovim_sdk::declare! {
    api keys ver 1 {
        0 run(args: Args) -> Rd: READ;
        1 value(request: Request) -> (): READ;
    }
    record Request { surface: utf8(256), args: Input }
    record Input { target: utf8(256), notation: utf8(1024) }
    record Args { cwd: Rd, target: utf8(256), notation: utf8(1024) }
}

/// What a run takes, beside the api it belongs to.
pub use keys::Args;
pub(crate) use keys::{decl, dispatch};

impl keys::Api for Sysutils {
    fn value(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        request: keys::Request,
    ) -> Result<(), Error> {
        let surface = crate::values::surface(ctx, &request.surface)?;
        send(
            ctx,
            &Args {
                cwd: crate::values::cwd(ctx, surface)?,
                target: request.args.target,
                notation: request.args.notation,
            },
        )
    }

    fn run(&self, ctx: &dyn Calls, rd: Rd, args: Args) -> Result<Rd, Error> {
        send(ctx, &args)?;
        self.cell(ctx, rd, Vec::new())
    }
}

fn send(ctx: &dyn Calls, args: &Args) -> Result<(), Error> {
    let target = cell::resolve(ctx, args.cwd, &args.target)?;
    let named = notation::keys(&args.notation).ok_or(Error::Invalid)?;
    let mut codes = Vec::with_capacity(named.len() * 8);
    for key in named {
        codes.extend(key.code().to_le_bytes());
    }
    ops::put(ctx, target, codes).map(|_| ())
}
