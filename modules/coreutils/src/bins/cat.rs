//! Concatenate resolved targets: a file's bytes, a typed cell's text.
//!
//! A cell whose api has no method declares the type of its value, and
//! that value is shown as text; `-raw` keeps its bytes. A target without
//! a byte reader refuses the value. `follow` owns incremental reads and
//! cancellation.

use alloc::vec::Vec;

use reovim_kernel_interface::{Calls, Error, Handle, Rd, Rights, Ty};
use reovim_sdk::{dynamic, ops};

use crate::Coreutils;

reovim_sdk::declare! {
    api cat ver 2 {
        1 value(request: Request) -> [u8; 1_048_576]: READ;
    }
    record Request { surface: utf8(256), args: Input }
    record Input { raw: bool, targets: [utf8(256); 64] }
}

pub(crate) use cat::{decl, dispatch};

/// Most bytes one value holds; past it the answer is `NoSpace`.
const MOST: usize = 1_048_576;
const CHUNK: u32 = 64 * 1024;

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
            .map(|target| crate::values::target(ctx, cwd, target))
            .collect::<Result<Vec<_>, _>>()?;
        let mut held = Vec::new();
        for target in targets {
            held.extend(shown(ctx, target, request.args.raw)?);
            (held.len() <= MOST).then_some(()).ok_or(Error::NoSpace)?;
        }
        Ok(held)
    }
}

/// What one target prints.
fn shown(ctx: &dyn Calls, target: Rd, raw: bool) -> Result<Vec<u8>, Error> {
    let bytes = bytes(ctx, target)?;
    if raw {
        return Ok(bytes);
    }
    Ok(text(ctx, target, &bytes).unwrap_or(bytes))
}

fn bytes(ctx: &dyn Calls, target: Rd) -> Result<Vec<u8>, Error> {
    let h = ctx.open(target, Rights::READ)?;
    let held = whole(ctx, h);
    let _ = ops::close(ctx, h);
    held
}

/// Every byte through `h`, given up once there are more than fit.
fn whole(ctx: &dyn Calls, h: Handle) -> Result<Vec<u8>, Error> {
    let mut held = Vec::new();
    while held.len() <= MOST {
        let chunk = ops::read(ctx, h, held.len() as u64, CHUNK)?;
        if chunk.is_empty() {
            return Ok(held);
        }
        held.extend(chunk);
    }
    Err(Error::NoSpace)
}

/// The value in `bytes` by the type `target` declares for it. `None` for
/// a cell that declares none, or that holds no single value of it.
fn text(ctx: &dyn Calls, target: Rd, bytes: &[u8]) -> Option<Vec<u8>> {
    let apis = ops::info(ctx, target).ok()?.apis;
    apis.into_iter().find_map(|hash| {
        let decl = ops::decl(ctx, hash).ok()?;
        if !decl.methods.is_empty() {
            return None;
        }
        let (name, fields) = decl.records.into_iter().next()?;
        dynamic::show(&Ty::Record(name, fields), bytes).ok()
    })
}
