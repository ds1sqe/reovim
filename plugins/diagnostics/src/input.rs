//! Granted, bounded source capture; no file I/O crosses the worker boundary.

use alloc::{string::String, vec::Vec};
use reovim_client_api::analysis;
use reovim_kernel_interface::{Calls, Error, Rd, Rights};
use reovim_sdk::{cell, ops, walk::ROOT};

pub const BYTES: usize = 8 * 1024 * 1024;

pub fn bytes(ctx: &dyn Calls, rd: Rd, limit: usize) -> Result<Vec<u8>, Error> {
    let h = ctx.open(rd, Rights::READ)?;
    let result = captured(ctx, h, limit);
    let _ = ops::close(ctx, h);
    result
}

fn captured(
    ctx: &dyn Calls,
    h: reovim_kernel_interface::Handle,
    limit: usize,
) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    loop {
        let len = u32::try_from((limit - bytes.len() + 1).min(8192))
            .map_err(|_| Error::Invalid)?;
        let chunk = ops::read(ctx, h, bytes.len() as u64, len)?;
        if chunk.is_empty() {
            return Ok(bytes);
        }
        if chunk.len() > limit - bytes.len() {
            return Err(Error::NoSpace);
        }
        bytes.extend(chunk);
    }
}

pub fn file(
    ctx: &dyn Calls,
    path: &str,
    cached: Option<&analysis::File>,
    limit: usize,
) -> Result<analysis::File, Error> {
    let (source, version) = identity(ctx, path)?;
    if let Some(cached) =
        cached.filter(|f| f.source == source && f.version == version)
    {
        if cached.text.len() > limit {
            return Err(Error::NoSpace);
        }
        return Ok(cached.clone());
    }
    let text = String::from_utf8(bytes(ctx, source, limit)?)
        .map_err(|_| Error::Invalid)?;
    if identity(ctx, path)? != (source, version) {
        return Err(Error::Stale);
    }
    Ok(analysis::File { path: path.into(), source, version, text })
}

pub fn identity(ctx: &dyn Calls, path: &str) -> Result<(Rd, u64), Error> {
    let native = cell::resolve(ctx, ROOT, path)?;
    let visible = visible(ctx, native)?;
    let version = if visible == native {
        ops::info(ctx, native)?.mtime
    } else {
        crate::resource::generation(ctx, visible)?
    };
    Ok((visible, version))
}

fn visible(ctx: &dyn Calls, native: Rd) -> Result<Rd, Error> {
    let list = cell::resolve(ctx, ROOT, "/self/dev/buffers")?;
    for draft in ops::children(ctx, list)? {
        if names(ctx, draft)? == Some(native) {
            return Ok(draft);
        }
    }
    Ok(native)
}

fn names(ctx: &dyn Calls, draft: Rd) -> Result<Option<Rd>, Error> {
    let pointer = match ops::lookup(ctx, draft, "source") {
        Ok(pointer) => pointer,
        Err(Error::Invalid | Error::Unsupported) => return Ok(None),
        Err(error) => return Err(error),
    };
    reovim_sdk::decode(&ops::bytes(ctx, pointer)?).map(Some)
}

pub fn keys(ctx: &dyn Calls, paths: &[String]) -> Vec<Option<(Rd, u64)>> {
    paths.iter().map(|path| identity(ctx, path).ok()).collect()
}
