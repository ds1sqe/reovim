//! Capture semantic directory entries, then render a Listing on demand.
//!
//! Final presentation uses the surface width/color; evaluation casts are
//! plain one-name-per-line data. `watch` owns resource event streams.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write as _;

use reovim_kernel_interface::{Calls, Error, Rd};
use reovim_sdk::cell;

use crate::Coreutils;
use crate::format::{self, Entry};

reovim_sdk::declare! {
    use crate::values::values::Listing;
    api ls ver 1 {
        1 value(request: Request) -> Listing: READ;
        2 show(request: Show) -> utf8(1_048_576): READ;
    }
    record Request { surface: utf8(256), args: Input }
    record Input { long: bool, all: bool, targets: [utf8(256); 64] }
    record Show { surface: utf8(256), presentation: bool, args: Listing }
}

pub(crate) use ls::{decl, dispatch};

impl ls::Api for Coreutils {
    fn value(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        request: ls::Request,
    ) -> Result<crate::values::Listing, Error> {
        let surface = crate::values::surface(ctx, &request.surface)?;
        let cwd = crate::values::cwd(ctx, surface)?;
        let mut targets = request.args.targets;
        if targets.is_empty() {
            targets.push(String::new());
        }
        let mut entries = Vec::new();
        for (group, target) in targets.iter().enumerate() {
            let rd = cell::resolve(ctx, cwd, target)?;
            entries.extend(crate::values::entries(ctx, rd, group as u64)?);
        }
        Ok(crate::values::Listing {
            entries,
            targets,
            long: request.args.long,
            all: request.args.all,
        })
    }

    fn show(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        request: ls::Show,
    ) -> Result<String, Error> {
        let surface = crate::values::surface(ctx, &request.surface)?;
        let color = request.presentation && crate::values::color(ctx, surface)?;
        let width = if request.presentation {
            crate::values::screen(ctx, surface)?
        } else {
            0
        };
        shown(ctx, &request.args, color, width)
    }
}

fn shown(
    ctx: &dyn Calls,
    listing: &crate::values::Listing,
    color: bool,
    width: u64,
) -> Result<String, Error> {
    let mut text = String::new();
    for (group, target) in listing.targets.iter().enumerate() {
        let gap = if text.is_empty() { "" } else { "\n" };
        if listing.targets.len() > 1 {
            let _ = writeln!(text, "{gap}{target}:");
        }
        let entries: Vec<_> = listing
            .entries
            .iter()
            .filter(|entry| entry.group == group as u64)
            .map(crate::values::restored)
            .collect();
        text.push_str(&shown_group(ctx, &entries, listing, color, width)?);
    }
    Ok(text)
}

fn shown_group(
    ctx: &dyn Calls,
    entries: &[Entry],
    listing: &crate::values::Listing,
    color: bool,
    width: u64,
) -> Result<String, Error> {
    if listing.long {
        return entries
            .iter()
            .map(|entry| format::long_line(ctx, entry, listing.all, color))
            .collect();
    }
    let names: Vec<_> = entries
        .iter()
        .map(|entry| {
            let name = format::painted(&entry.name, &entry.info, color);
            if listing.all { format!("{} {name}", entry.rd.0) } else { name }
        })
        .collect();
    Ok(format::laid_out(&names, width))
}
