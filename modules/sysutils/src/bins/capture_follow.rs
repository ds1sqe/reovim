//! A stream of rendered screen snapshots, with explicit screen semantics.

use crate::Sysutils;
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
        let cwd = crate::values::cwd(ctx, surface)?;
        self.capture_stream(ctx, rd, cwd, &request.args.target)
    }
}
