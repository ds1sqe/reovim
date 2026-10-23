//! A stream of rendered screen snapshots, with explicit screen semantics.

use crate::{Sysutils, bins::capture};
use reovim_kernel_interface::{Calls, Error, Rd};

reovim_sdk::declare! {
    api capture_follow ver 1 {
        1 value(request: Request) -> Rd: READ;
    }
    record Request { surface: utf8(256), args: Input }
    record Input { target: utf8(256) }
}

pub(crate) use capture_follow::{decl, dispatch};

impl capture_follow::Api for Sysutils {
    fn value(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        request: capture_follow::Request,
    ) -> Result<Rd, Error> {
        let surface = crate::values::surface(ctx, &request.surface)?;
        let args = capture::Args {
            f: true,
            cwd: crate::values::cwd(ctx, surface)?,
            target: request.args.target,
        };
        <Self as capture::capture::Api>::run(self, ctx, rd, args)
    }
}
