//! Discovery and sequence cursors, independent of notification expiry.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use reovim_client_api::chrome::messages;
use reovim_kernel_interface::{
    Calls, Error, Event, Flags, Handle, Kind, Rd, Rights,
};
use reovim_sdk::{cell, decode, log, ops, walk::ROOT};

use super::State;

pub struct Source {
    rd: Rd,
    h: Handle,
    name: String,
    next: u64,
    log: bool,
    /// Until the first look: when this Client came. The log holds what
    /// others wrote before that.
    since: Option<u64>,
    /// The Server was silent: read it again next time.
    late: bool,
}

pub fn discover(
    ctx: &dyn Calls,
    plugins: Rd,
    state: &mut State,
) -> Result<Vec<Rd>, Error> {
    let homes = ops::children(ctx, plugins)?;
    let mut fresh = Vec::new();
    state.homes.retain(|(rd, h)| {
        let kept = homes.contains(rd);
        if !kept && let Some(h) = h {
            ops::shut(ctx, &[*h]);
        }
        kept
    });
    for home in homes {
        discover_home(ctx, home, state, &mut fresh)?;
    }
    let log = cell::resolve(ctx, ROOT, "/sys/log")?;
    let since = if state.sources.iter().any(|source| source.log) {
        None
    } else {
        Some(came(ctx, plugins)?)
    };
    attach(ctx, log, "/sys/log".into(), true, since, state, &mut fresh)?;
    state.sources.retain(|source| {
        let kept = fresh.contains(&source.rd);
        if !kept {
            ops::shut(ctx, &[source.h]);
        }
        kept
    });
    Ok(fresh)
}

/// When this Client came, on the clock that stamps the log. Its own
/// clock counts from elsewhere, so only the time since is taken from it.
/// A pause between the two reads would move the answer, so the closest
/// of a few counts, taken as halfway. It is as exact as one read.
fn came(ctx: &dyn Calls, plugins: Rd) -> Result<u64, Error> {
    let time = cell::resolve(ctx, ROOT, "/sys/info/time")?;
    let clock = cell::resolve(ctx, ROOT, "/self/dev/clock")?;
    let born = ops::info(ctx, plugins)?.ctime;
    let h = ctx.open(time, Rights::READ)?;
    let came = closest(ctx, h, clock, born);
    ops::shut(ctx, &[h]);
    came
}

fn closest(
    ctx: &dyn Calls,
    time: Handle,
    clock: Rd,
    born: u64,
) -> Result<u64, Error> {
    let mut closest = (u64::MAX, 0);
    for _ in 0..4 {
        let before = stamp(ctx, time)?;
        let now: u64 = decode(&ops::bytes(ctx, clock)?)?;
        let apart = stamp(ctx, time)?.saturating_sub(before);
        let here = now.saturating_sub(born);
        closest =
            closest.min((apart, (before + apart / 2).saturating_sub(here)));
    }
    Ok(closest.1)
}

fn stamp(ctx: &dyn Calls, time: Handle) -> Result<u64, Error> {
    core::str::from_utf8(&ops::read(ctx, time, 0, 64)?)
        .ok()
        .and_then(|text| text.trim().parse().ok())
        .ok_or(Error::Invalid)
}

fn discover_home(
    ctx: &dyn Calls,
    home: Rd,
    state: &mut State,
    fresh: &mut Vec<Rd>,
) -> Result<(), Error> {
    let info = ops::info(ctx, home)?;
    if !info.flags.contains(Flags::CONTAINER) {
        return Ok(());
    }
    if !state.homes.iter().any(|h| h.0 == home) {
        let watching = info
            .flags
            .contains(Flags::READ)
            .then(|| ops::watch(ctx, home))
            .transpose()?;
        state.homes.push((home, watching));
    }
    let Some(rd) = ops::children(ctx, home)?.into_iter().find(|rd| {
        ops::info(ctx, *rd).is_ok_and(|i| {
            i.name.as_deref() == Some("messages")
                && i.apis.contains(&messages::hash())
                && i.flags.contains(Flags::READ)
        })
    }) else {
        return Ok(());
    };
    let name = info.name.unwrap_or_else(|| format!("rd:{}", home.0));
    attach(ctx, rd, name, false, None, state, fresh)
}

fn attach(
    ctx: &dyn Calls,
    rd: Rd,
    name: String,
    log: bool,
    since: Option<u64>,
    state: &mut State,
    fresh: &mut Vec<Rd>,
) -> Result<(), Error> {
    if !state.sources.iter().any(|source| source.rd == rd) {
        let h = ops::watch(ctx, rd)?;
        let late = false;
        state.sources.push(Source { rd, h, name, next: 1, log, since, late });
    }
    fresh.push(rd);
    Ok(())
}

pub fn collect(
    ctx: &dyn Calls,
    sources: &mut Vec<Source>,
    state: &mut State,
    now: u64,
    events: &[Event],
    fresh: &[Rd],
    all: bool,
) {
    sources.retain(|source| {
        let gone =
            events.iter().any(|e| e.rd == source.rd && e.kind == Kind::Gone);
        if gone {
            ops::shut(ctx, &[source.h]);
        }
        !gone
    });
    state.homes.retain(|(rd, h)| {
        let gone = events.iter().any(|e| e.rd == *rd && e.kind == Kind::Gone);
        if gone && let Some(h) = h {
            ops::shut(ctx, &[*h]);
        }
        !gone
    });
    // The last observed append wins across streams, not discovery order.
    sources.sort_by_key(|source| {
        events.iter().rfind(|e| e.rd == source.rd).map_or(0, |e| e.seq)
    });
    for source in sources {
        let changed = events.iter().any(|e| e.rd == source.rd);
        if !(all || changed || source.late || fresh.contains(&source.rd)) {
            continue;
        }
        let drained = drain(ctx, source, state, now);
        source.late = drained == Err(Error::Busy);
        if let Err(error) = drained
            && !source.late
        {
            let text = format!("{}: messages: {error:?}", source.name);
            state.admit(&source.name, 3, &text, now);
        }
    }
}

fn drain(
    ctx: &dyn Calls,
    source: &mut Source,
    state: &mut State,
    now: u64,
) -> Result<(), Error> {
    loop {
        let bytes = ops::read(ctx, source.h, source.next, 65536)?;
        if bytes.is_empty() {
            source.since = None;
            return Ok(());
        }
        let before = source.next;
        batch(source, state, &bytes, now)?;
        if source.next == before {
            return Err(Error::Invalid);
        }
    }
}

fn batch(
    source: &mut Source,
    state: &mut State,
    bytes: &[u8],
    now: u64,
) -> Result<(), Error> {
    if source.log {
        return log_batch(source, state, bytes, now);
    }
    for entry in reovim_client_region::messages::parse(bytes)? {
        if !advance(source, state, entry.seq, now)? {
            continue;
        }
        if !entry.text.is_empty() {
            state.admit(&source.name, entry.level, &entry.text, now);
            state.owner = Some(source.rd);
        } else if state.owner == Some(source.rd) {
            state.dismiss();
        }
    }
    Ok(())
}

fn log_batch(
    source: &mut Source,
    state: &mut State,
    bytes: &[u8],
    now: u64,
) -> Result<(), Error> {
    for entry in log::parse(bytes) {
        // On the first look nothing is lost, and what is old is behind.
        if let Some(since) = source.since {
            let old = entry.time < since && entry.mark != log::START;
            source.next = entry.seq + u64::from(old);
        }
        if advance(source, state, entry.seq, now)? && entry.level <= 4 {
            state.admit(&source.name, entry.level, &entry.text(), now);
        }
    }
    Ok(())
}

fn advance(
    source: &mut Source,
    state: &mut State,
    seq: u64,
    now: u64,
) -> Result<bool, Error> {
    if seq < source.next {
        return Ok(false);
    }
    if seq > source.next {
        let text = format!(
            "{}: messages {}..{} were lost",
            source.name,
            source.next,
            seq - 1
        );
        state.admit(&source.name, 4, &text, now);
    }
    source.next = seq.checked_add(1).ok_or(Error::NoSpace)?;
    Ok(true)
}
