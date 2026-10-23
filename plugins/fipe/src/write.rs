//! File writes through the tree and the caller's granted rights.

use alloc::vec::Vec;
use fipe::value::Value;
use reovim_kernel_interface::{Calls, Error, Rd, Rights};
use reovim_sdk::{cell, decode, encode, env, ops, walk::ROOT};

pub fn write(
    ctx: &dyn Calls,
    surface: &str,
    command: &str,
    args: &[Value],
) -> Result<(), Error> {
    let [Value::Text(path), Value::Seq(values)] = args else {
        return Err(Error::Invalid);
    };
    let bytes = values
        .iter()
        .map(|value| match value {
            Value::Int(n) => u8::try_from(*n).map_err(|_| Error::Invalid),
            _ => Err(Error::Invalid),
        })
        .collect::<Result<Vec<_>, _>>()?;
    let root = cell::resolve(ctx, ROOT, "/module/fs/root")?;
    let cwd = if path.starts_with('/') {
        ROOT
    } else {
        let home = cell::resolve(ctx, ROOT, surface)?;
        env::get(ctx, home, "cwd")?
            .map_or(Ok(root), |path| cell::resolve(ctx, ROOT, &path))?
    };
    let target = target(ctx, root, cwd, path)?;
    let at = if command == "append" {
        u64::try_from(ops::bytes(ctx, target)?.len())
            .map_err(|_| Error::NoSpace)?
    } else {
        0
    };
    let h = ctx.open(target, Rights::WRITE)?;
    let expected = bytes.len();
    let written = ops::write(ctx, h, at, bytes);
    let closed = ops::close(ctx, h);
    if usize::try_from(written?).ok() != Some(expected) {
        return Err(Error::Busy);
    }
    closed
}

fn target(ctx: &dyn Calls, root: Rd, cwd: Rd, path: &str) -> Result<Rd, Error> {
    // Validate the parent before lookup or creation can affect a file.
    let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
    if matches!(name, "" | "." | "..") {
        return Err(Error::Denied);
    }
    let parent = if parent.is_empty() && path.starts_with('/') {
        ROOT
    } else {
        cell::resolve(ctx, cwd, parent)?
    };
    writable(ctx, root, parent)?;
    match ops::lookup(ctx, parent, name) {
        Ok(rd) => Ok(rd),
        Err(Error::Invalid | Error::Gone) => {
            let (api, method) = ops::method(ctx, parent, "create")?;
            let out = ops::call(
                ctx,
                parent,
                api,
                &method,
                encode(&alloc::string::String::from(name)),
            )?;
            decode(&out)
        }
        Err(error) => Err(error),
    }
}

fn writable(ctx: &dyn Calls, root: Rd, mut at: Rd) -> Result<(), Error> {
    loop {
        if at == root {
            return Ok(());
        }
        if at == ROOT {
            return Err(Error::Denied);
        }
        at = ops::parent(ctx, at)?;
    }
}
