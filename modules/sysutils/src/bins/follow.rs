//! Raw appended bytes; the returned stream owns its watch until closed.

use alloc::boxed::Box;
use alloc::vec::Vec;

use reovim_kernel_interface::{Calls, Error, Handle, Kind, Rd};
use reovim_sdk::cell::Follow;
use reovim_sdk::{cell, ops};

use crate::Sysutils;

reovim_sdk::declare! {
    api follow ver 1 {
        1 value(request: Request) -> Rd: READ;
    }
    record Request { surface: utf8(256), args: Input }
    record Input { target: utf8(256), n: u64 }
}

pub(crate) use follow::{decl, dispatch};

impl follow::Api for Sysutils {
    fn value(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        request: follow::Request,
    ) -> Result<Rd, Error> {
        let surface = crate::values::surface(ctx, &request.surface)?;
        let cwd = crate::values::cwd(ctx, surface)?;
        let target = cell::resolve(ctx, cwd, &request.args.target)?;
        let h = ops::watch(ctx, target)?;
        let begun = begin(ctx, target).inspect_err(|_| ops::shut(ctx, &[h]));
        let (cursor, first) = begun?;
        let follow = Appended {
            h,
            target,
            cursor,
            at: first.len(),
            left: (request.args.n != 0).then_some(request.args.n),
        };
        self.following(ctx, rd, first, Box::new(follow))
    }
}

fn begin(ctx: &dyn Calls, target: Rd) -> Result<(u64, Vec<u8>), Error> {
    let cursor = ops::since(ctx, 0)?.1;
    Ok((cursor, ops::bytes(ctx, target)?))
}

struct Appended {
    h: Handle,
    target: Rd,
    cursor: u64,
    at: usize,
    left: Option<u64>,
}

impl Follow for Appended {
    fn more(&mut self, ctx: &dyn Calls) -> Result<Option<Vec<u8>>, Error> {
        if self.left == Some(0) {
            return Ok(None);
        }
        let (events, cursor) = ops::since(ctx, self.cursor)?;
        self.cursor = cursor;
        // The change may be among events that were missed.
        let changed = events.iter().any(|event| {
            event.kind == Kind::Overflow
                || event.kind == Kind::Modify && event.rd == self.target
        });
        if !changed {
            return Ok(Some(Vec::new()));
        }
        let bytes = ops::bytes(ctx, self.target)?;
        if bytes.len() < self.at {
            self.at = 0;
        }
        let appended = bytes[self.at..].to_vec();
        self.at = bytes.len();
        if !appended.is_empty() {
            self.left = self.left.map(|left| left.saturating_sub(1));
        }
        Ok(Some(appended))
    }

    fn end(&mut self, ctx: &dyn Calls) {
        ops::shut(ctx, &[self.h]);
    }
}
