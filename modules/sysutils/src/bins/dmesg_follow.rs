//! The log follower, preserving dmesg's timestamp and filter policy.

use crate::{Sysutils, bins::dmesg};
use reovim_kernel_interface::{Calls, Error, Rd};

reovim_sdk::declare! {
    api dmesg_follow ver 1 {
        1 value(request: Request) -> Rd: READ;
    }
    record Request { surface: utf8(256), args: Input }
    record Input {
        t: bool, T: bool, H: bool, d: bool, r: bool, x: bool, k: bool,
        W: bool, f: utf8(256), l: utf8(256)
    }
}

pub(crate) use dmesg_follow::{decl, dispatch};

impl dmesg_follow::Api for Sysutils {
    fn value(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        request: dmesg_follow::Request,
    ) -> Result<Rd, Error> {
        let surface = crate::values::surface(ctx, &request.surface)?;
        let input = request.args;
        let args = dmesg::Args {
            t: input.t,
            T: input.T,
            H: input.H,
            d: input.d,
            r: input.r,
            x: input.x,
            k: input.k,
            w: !input.W,
            W: input.W,
            f: input.f,
            l: input.l,
            color: crate::values::color(ctx, surface)?,
        };
        <Self as dmesg::dmesg::Api>::run(self, ctx, rd, args)
    }
}
