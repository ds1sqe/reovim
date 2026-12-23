//! Log values and their semantic formatting context.

use alloc::string::String;
use alloc::vec::Vec;

use reovim_kernel_interface::{Calls, Error, Rd};
use reovim_sdk::log::Entry as LogEntry;
use reovim_sdk::{cell, env, walk::ROOT};

reovim_sdk::declare! {
    api values ver 1 {}
    record View {
        log: bool, t: bool, T: bool, H: bool, d: bool, r: bool, x: bool,
        boot: u64, previous: bool, last: u64
    }
    record Entry {
        seq: u64, time: u64, mark: utf8(256), level: u8,
        data: [u8; 65_536], view: View
    }
}

pub use values::{Entry, View};

pub fn surface(ctx: &dyn Calls, path: &str) -> Result<Rd, Error> {
    cell::resolve(ctx, ROOT, path)
}

pub fn cwd(ctx: &dyn Calls, surface: Rd) -> Result<Rd, Error> {
    let path = env::get(ctx, surface, "cwd")?.unwrap_or_else(|| "/".into());
    cell::resolve(ctx, ROOT, &path)
}

pub fn color(ctx: &dyn Calls, surface: Rd) -> Result<bool, Error> {
    Ok(env::get(ctx, surface, "color")?
        .is_some_and(|value| matches!(value.as_str(), "true" | "1")))
}

pub fn entry(entry: reovim_sdk::log::Entry, view: View) -> Entry {
    Entry {
        seq: entry.seq,
        time: entry.time,
        mark: entry.mark,
        level: entry.level,
        data: entry.bytes,
        view,
    }
}

pub fn restored(entry: &Entry) -> reovim_sdk::log::Entry {
    reovim_sdk::log::Entry {
        seq: entry.seq,
        time: entry.time,
        mark: entry.mark.clone(),
        level: entry.level,
        bytes: entry.data.clone(),
    }
}

pub fn shown(
    ctx: &dyn Calls,
    surface: &str,
    presentation: bool,
    entry: &Entry,
) -> Result<String, Error> {
    if entry.level > 7 {
        return Err(Error::Invalid);
    }
    if entry.view.log {
        return Ok(restored(entry).line());
    }
    let surface = self::surface(ctx, surface)?;
    crate::bins::dmesg::shown_entry(
        ctx,
        entry,
        presentation && color(ctx, surface)?,
    )
}

pub fn read(
    ctx: &dyn Calls,
    from: u64,
) -> Result<(Option<LogEntry>, Vec<LogEntry>), Error> {
    let h = crate::entries::open(ctx)?;
    let result = crate::entries::from(ctx, h, from);
    let closed = reovim_sdk::ops::close(ctx, h);
    let entries = result?;
    closed?;
    Ok(crate::entries::newest(entries))
}
