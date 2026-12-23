//! File writes through the tree and the caller's granted rights.

use alloc::vec::Vec;
use fipe::value::Value;
use reovim_fs_api::climb::{climbed, parent_in_tree};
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
    let mut bytes = values
        .iter()
        .map(|value| match value {
            Value::Int(n) => u8::try_from(*n).map_err(|_| Error::Invalid),
            _ => Err(Error::Invalid),
        })
        .collect::<Result<Vec<_>, _>>()?;
    let cwd = from(ctx, surface, path)?;
    let target = target(ctx, cwd, path)?;
    if command == "append" {
        let mut held = ops::bytes(ctx, target)?;
        held.extend(bytes);
        bytes = held;
    }
    let h = ctx.open(target, Rights::WRITE)?;
    let expected = bytes.len();
    let written = ops::write(ctx, h, 0, bytes);
    let closed = ops::close(ctx, h);
    if usize::try_from(written?).ok() != Some(expected) {
        return Err(Error::Busy);
    }
    closed
}

fn target(ctx: &dyn Calls, cwd: Rd, path: &str) -> Result<Rd, Error> {
    let (cwd, path) = climbed(ctx, cwd, path, parent_in_tree)?;
    match cell::resolve(ctx, cwd, path) {
        Ok(rd) => return Ok(rd),
        Err(Error::Invalid | Error::Gone) => {}
        Err(error) => return Err(error),
    }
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
    match ops::lookup(ctx, parent, name) {
        Ok(rd) => Ok(rd),
        Err(Error::Invalid | Error::Gone) => {
            let root = cell::resolve(ctx, ROOT, "/module/fs/root")?;
            // Nothing is made outside the files, so the name is missing.
            writable(ctx, root, parent).map_err(|_| Error::Invalid)?;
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

pub fn pour(
    ctx: &dyn Calls,
    surface: &str,
    path: &str,
    source: Rd,
    cells: &cell::Cells,
) -> Result<Rd, Error> {
    let parent = cell::resolve(ctx, ROOT, "/self/fipe/exec")?;
    let mut source = cell::Open::stream(ctx, source)?;
    let opened = destination(ctx, surface, path);
    let (target, output) = opened.inspect_err(|_| {
        let _ = source.close(ctx);
    })?;
    let offset = file_offset(ctx, target).inspect_err(|_| {
        let _ = source.close(ctx);
        let _ = ops::close(ctx, output);
    })?;
    cells.follow(
        ctx,
        reovim_kernel_interface::DriverId(0),
        parent,
        Vec::new(),
        alloc::boxed::Box::new(Pour { source, target, output, offset }),
    )
}

fn destination(
    ctx: &dyn Calls,
    surface: &str,
    path: &str,
) -> Result<(Rd, reovim_kernel_interface::Handle), Error> {
    let cwd = from(ctx, surface, path)?;
    let rd = target(ctx, cwd, path)?;
    Ok((rd, ctx.open(rd, Rights::WRITE)?))
}

struct Pour {
    source: cell::Open,
    target: Rd,
    output: reovim_kernel_interface::Handle,
    offset: Option<u64>,
}
impl cell::Follow for Pour {
    fn more(&mut self, ctx: &dyn Calls) -> Result<Option<Vec<u8>>, Error> {
        let (bytes, ended) = self.source.more(ctx)?;
        if !bytes.is_empty() {
            self.append(ctx, bytes)?;
        }
        Ok(if ended { None } else { Some(Vec::new()) })
    }
    fn end(&mut self, ctx: &dyn Calls) {
        let _ = self.source.close(ctx);
        let _ = ops::close(ctx, self.output);
    }
}

impl Pour {
    fn append(&mut self, ctx: &dyn Calls, bytes: Vec<u8>) -> Result<(), Error> {
        let (at, bytes) = if let Some(at) = self.offset {
            (at, bytes)
        } else {
            let mut held = ops::bytes(ctx, self.target)?;
            held.extend(bytes);
            (0, held)
        };
        let expected = bytes.len();
        let written = ops::write(ctx, self.output, at, bytes)?;
        if usize::try_from(written).ok() != Some(expected) {
            return Err(Error::Busy);
        }
        self.offset = self.offset.map(|offset| offset + u64::from(written));
        Ok(())
    }
}

fn file_offset(ctx: &dyn Calls, target: Rd) -> Result<Option<u64>, Error> {
    let root = match cell::resolve(ctx, ROOT, "/module/fs/root") {
        Ok(root) => root,
        Err(Error::Invalid | Error::Unsupported) => return Ok(None),
        Err(error) => return Err(error),
    };
    match writable(ctx, root, target) {
        Ok(()) => u64::try_from(ops::bytes(ctx, target)?.len())
            .map(Some)
            .map_err(|_| Error::NoSpace),
        Err(Error::Denied) => Ok(None),
        Err(error) => Err(error),
    }
}

pub fn from(ctx: &dyn Calls, surface: &str, path: &str) -> Result<Rd, Error> {
    if path.starts_with('/') {
        return Ok(ROOT);
    }
    let home = cell::resolve(ctx, ROOT, surface)?;
    let cwd =
        env::get(ctx, home, "cwd")?.unwrap_or_else(|| "/module/fs/root".into());
    cell::resolve(ctx, ROOT, &cwd)
}
