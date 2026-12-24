//! Follow resource events by identity.
//!
//! Render each event's sequence, kind and name. The returned stream owns
//! its watch until cancellation.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use reovim_kernel_interface::{Calls, Error, Event, Handle, Kind, Op, Rd};
use reovim_sdk::cell::{self, Follow};
use reovim_sdk::ops;
use reovim_sdk::sgr::{BOLD, GREEN, RED, YELLOW, paint};
use reovim_sdk::shown::one_line;

use crate::Sysutils;

reovim_sdk::declare! {
    api watch ver 1 {
        1 value(request: Request) -> Rd: READ;
    }
    record Request { surface: utf8(256), args: Input }
    record Input { target: utf8(256) }
}

pub(crate) use watch::{decl, dispatch};

impl watch::Api for Sysutils {
    fn value(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        request: watch::Request,
    ) -> Result<Rd, Error> {
        let surface = crate::values::surface(ctx, &request.surface)?;
        let cwd = crate::values::cwd(ctx, surface)?;
        let color = crate::values::color(ctx, surface)?;
        let target = cell::resolve(ctx, cwd, &request.args.target)?;
        // Named before the watch, so a run that fails leaves nothing
        // open; a name that changes after is a Move the run says.
        let info = ops::info(ctx, target)?;
        let name = info.name.unwrap_or_else(|| format!("rd:{}", target.0));
        let h = ops::watch(ctx, target)?;
        // The watch is the cell's once there is one to keep it: a run
        // that ends before that hands it back here.
        let since = ops::since(ctx, 0);
        let cursor = since.inspect_err(|_| ops::shut(ctx, &[h]))?.1;
        let happening = Happening { h, target, name, color, cursor };
        self.following(ctx, rd, Vec::new(), Box::new(happening))
    }
}

/// Between reads: the handle that holds the watch, what is watched and
/// what it is called, whether the lines are painted, and this
/// follower's own place in the Kernel's event ring.
struct Happening {
    h: Handle,
    target: Rd,
    name: String,
    color: bool,
    cursor: u64,
}

impl Follow for Happening {
    fn more(&mut self, ctx: &dyn Calls) -> Result<Option<Vec<u8>>, Error> {
        let (events, cursor) = ops::since(ctx, self.cursor)?;
        self.cursor = cursor;
        let mut text = String::new();
        // The Kernel says of no resource what it no longer holds: an
        // Overflow names the root, whatever is watched.
        let told = |event: &&Event| {
            event.rd == self.target || event.kind == Kind::Overflow
        };
        for event in events.iter().filter(told) {
            text.push_str(&self.line(ctx, *event));
        }
        Ok(Some(text.into_bytes()))
    }

    fn end(&mut self, ctx: &dyn Calls) {
        let _ = ctx.submit(Op::Close { h: self.h });
    }
}

impl Happening {
    /// One event: `seq kind name`, the name of the child where the
    /// event names one, else of the target itself; an Overflow says what
    /// it means. In color the lines are for a screen, which must get no
    /// control character of a name.
    fn line(&self, ctx: &dyn Calls, event: Event) -> String {
        let named = |child: Rd| {
            let name = ops::info(ctx, child).ok().and_then(|info| info.name);
            name.unwrap_or_else(|| format!("rd:{}", child.0))
        };
        let name = event.child.map_or_else(|| self.name.clone(), named);
        let name = if self.color { one_line(&name) } else { name.into() };
        let missed = event.kind == Kind::Overflow;
        let more = if missed { ": events were missed" } else { "" };
        format!("{} {} {name}{more}\n", event.seq, self.kind(event.kind))
    }

    /// The kind of an event, colored as what it did: a Create green, a
    /// removal red, an Attrib or a Move yellow, a Modify as it is.
    fn kind(&self, kind: Kind) -> String {
        let color = self.color;
        match kind {
            Kind::Modify => "Modify".to_string(),
            Kind::Attrib => paint(color, YELLOW, "Attrib"),
            Kind::Create => paint(color, GREEN, "Create"),
            Kind::Delete => paint(color, RED, "Delete"),
            Kind::Move => paint(color, YELLOW, "Move"),
            Kind::Gone => paint(color, RED, "Gone"),
            Kind::Overflow => paint(color, BOLD, "Overflow"),
        }
    }
}
