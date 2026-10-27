#![no_std]
#![forbid(unsafe_code)]
//! What only a Plugin over one region of `/self/dev` needs, beside
//! reovim-client-api's declarations both sides spell.
//!
//! [`Region`] is the cells of `/self/dev` a Plugin reads and writes,
//! [`Surface`] is the `view` cell it serves over one, and [`drafted`]
//! opens the Buffer every Plugin that shows text opens its own way. A
//! Client links neither; only a Plugin does, `ctx` and `home` being
//! all it is handed.

extern crate alloc;

pub mod bufferlist;
pub mod messages;

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::{Cell, OnceCell, RefCell};

use reovim_client_api::chrome::regions;
use reovim_client_api::{buffers, keyboard, open, window};
use reovim_kernel_interface::{
    Calls, Decl, DriverId, Error, Flags, Handle, Kind, Rd, Reply, Rights, part,
};
use reovim_sdk::walk::ROOT;
use reovim_sdk::{cell, decode, ops};

/// Bytes asked for per read of a cell of `/self/dev`, each of which
/// holds one record or one short line of text.
const CHUNK: u32 = 64 * 1024;

/// The region a Plugin holds: the cells of `/self/dev` it reads and
/// writes, found once when the Client starts it.
///
/// A Plugin is handed `ctx` and its `home` and nothing else, so this
/// is how it reaches the Client's devices: what the region was opened
/// with, where the Client stands, what has been typed, how big the
/// region is, and the two cells that end this Plugin — `open`, which
/// gives the region away, and `exit`, which ends the Client.
///
/// Its primary keyboard subscription opens with the region context. A handoff
/// freezes it at its last acknowledgement: unconsumed admitted presses pass
/// to the arriving region in order. Byte Read acknowledges immediately.
/// Independent observers do not move that boundary.
#[derive(Debug)]
pub struct Region {
    /// Starts at the old region's unread position captured by its handoff;
    /// consumed keys are not replayed, unread admitted presses keep order.
    keyboard: Handle,
    consumer: bool,
    cwd: Rd,
    ask: Rd,
    size: Rd,
    open: Rd,
    exit: Rd,
}

impl Region {
    /// The attachment window during preparation, otherwise the focused one;
    /// every cell of `/self/dev` resolved and its primary keyboard opened.
    ///
    /// # Errors
    /// What the Client says; `Invalid` where there is no `/self/dev`,
    /// which is a Client this Plugin is not for.
    pub fn of(ctx: &dyn Calls) -> Result<Self, Error> {
        use reovim_client_api::windows::windows;
        let manager = cell::resolve(ctx, ROOT, "/self/dev/windows")?;
        if !ops::info(ctx, manager)?.apis.contains(&windows::hash()) {
            return Self::at(ctx, Self::focused(ctx)?);
        }
        let h = ctx.open(manager, Rights::READ)?;
        let mut calls = ctx;
        let target = windows::Call(&mut calls, h).attachment();
        ops::close(ctx, h)?;
        Self::at(ctx, target?)
    }

    /// The focused window identity, without opening its keyboard.
    ///
    /// # Errors
    /// Missing manager, refused query, or a retired focused window.
    pub fn focused(ctx: &dyn Calls) -> Result<Rd, Error> {
        use reovim_client_api::windows::windows;
        let manager = cell::resolve(ctx, ROOT, "/self/dev/windows")?;
        if ops::info(ctx, manager)?.apis.contains(&windows::hash()) {
            let h = ctx.open(manager, Rights::READ)?;
            let mut calls = ctx;
            let current = windows::Call(&mut calls, h).current();
            ops::close(ctx, h)?;
            Ok(current?.window)
        } else {
            ops::lookup(ctx, manager, "0")
        }
    }

    /// Bind an explicit window handle, without choosing layout or focus.
    ///
    /// ```no_run
    /// # use reovim_client_region::Region;
    /// # use reovim_kernel_interface::{Calls, Error, Rd};
    /// fn bind(ctx: &dyn Calls, window: Rd) -> Result<Region, Error> {
    ///     Region::at(ctx, window)
    /// }
    /// ```
    ///
    /// # Errors
    /// The window's missing cells, closed identity or open failure.
    pub fn at(ctx: &dyn Calls, root: Rd) -> Result<Self, Error> {
        let at = |name| cell::resolve(ctx, root, name);
        let keyboard = match at("input/keyboard") {
            Ok(rd) => rd,
            Err(Error::Invalid) => {
                cell::resolve(ctx, ROOT, "/self/dev/input/keyboard")?
            }
            Err(error) => return Err(error),
        };
        let cwd = cell::resolve(ctx, ROOT, "/self/dev/cwd")?;
        let ask = at("ask")?;
        let size = at("size")?;
        let open = cell::resolve(ctx, ROOT, "/self/dev/open")?;
        let exit = cell::resolve(ctx, ROOT, "/self/dev/exit")?;
        let consumer = ops::info(ctx, keyboard)?
            .apis
            .contains(&reovim_client_api::keyboard_consumer::hash());
        Ok(Self {
            consumer,
            keyboard: ctx.open(keyboard, Rights::READ)?,
            cwd,
            ask,
            size,
            open,
            exit,
        })
    }

    /// The bound region identity, as opposed to its Buffer identity.
    ///
    /// ```no_run
    /// # use reovim_client_region::Region;
    /// # use reovim_kernel_interface::{Calls, Error, Rd};
    /// fn bound(region: &Region, ctx: &dyn Calls) -> Result<Rd, Error> {
    ///     region.root(ctx)
    /// }
    /// ```
    ///
    /// # Errors
    /// A retired region or failure reading its parent.
    pub fn root(&self, ctx: &dyn Calls) -> Result<Rd, Error> {
        ops::parent(ctx, self.ask)
    }

    fn close(&self, ctx: &dyn Calls) -> Result<(), Error> {
        ops::close(ctx, self.keyboard)
    }

    /// What the region was opened with.
    ///
    /// # Errors
    /// What the read says; `Invalid` for bytes that are no `Ask`.
    pub fn ask(&self, ctx: &dyn Calls) -> Result<open::Ask, Error> {
        decode(&ops::bytes(ctx, self.ask)?)
    }

    /// Where the Client stands, under the root.
    ///
    /// # Errors
    /// What the read says.
    pub fn cwd(&self, ctx: &dyn Calls) -> Result<String, Error> {
        let held = ops::bytes(ctx, self.cwd)?;
        Ok(String::from_utf8_lossy(&held).into_owned())
    }

    /// How big the region is now.
    ///
    /// # Errors
    /// What the read says; `Invalid` for bytes that are no `Size`.
    pub fn size(&self, ctx: &dyn Calls) -> Result<window::Size, Error> {
        decode(&ops::bytes(ctx, self.size)?)
    }

    /// Every press this Plugin has not taken, in order: what one
    /// frame runs. A read with nothing to take is `Busy`, the stream
    /// not being over, so an empty answer is a frame with nothing
    /// typed.
    ///
    /// A press is handed on whole, the clock and the source the
    /// Client stamped with it: a code no [`Key`](reovim_client_api::Key)
    /// stands for is the reader's to drop, not this one's.
    ///
    /// # Errors
    /// What the read says, `Busy` apart.
    pub fn keys(&self, ctx: &dyn Calls) -> Result<Vec<keyboard::Press>, Error> {
        let mut keys = Vec::new();
        while let Some(press) = self.pressed(ctx)? {
            keys.push(press);
        }
        Ok(keys)
    }

    /// Prefetch available presses without consuming them on modern hosts.
    /// Legacy hosts keep byte Read's immediate consumption.
    ///
    /// # Errors
    /// A keyboard failure other than an empty/frozen stream (`Busy`).
    pub fn take_keys(
        &self,
        mut ctx: &dyn Calls,
    ) -> Result<Vec<keyboard::Press>, Error> {
        if !self.consumer {
            return self.keys(ctx);
        }
        let mut call =
            reovim_client_api::keyboard_consumer::Call(&mut ctx, self.keyboard);
        let mut keys = Vec::new();
        loop {
            match call.take() {
                Ok(press) => keys.push(press),
                Err(Error::Busy) => return Ok(keys),
                Err(error) => return Err(error),
            }
        }
    }

    /// Consume a FIFO prefix of presses returned by [`Self::take_keys`].
    /// Legacy hosts already consumed those presses while reading.
    ///
    /// # Errors
    /// A refused count or keyboard failure; refusal consumes no presses.
    pub fn acknowledge(
        &self,
        mut ctx: &dyn Calls,
        count: u64,
    ) -> Result<(), Error> {
        if !self.consumer {
            return Ok(());
        }
        reovim_client_api::keyboard_consumer::Call(&mut ctx, self.keyboard)
            .acknowledge(count)
    }

    /// One press, or nothing where the stream has none for this
    /// handle: a read with nothing to take is `Busy`.
    fn pressed(
        &self,
        ctx: &dyn Calls,
    ) -> Result<Option<keyboard::Press>, Error> {
        match ops::read(ctx, self.keyboard, 0, CHUNK) {
            Ok(bytes) => decode(&bytes).map(Some),
            Err(Error::Busy) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// The Client asked to show `target` here, in the Plugin `plugin`
    /// names or, with an empty name, in the one its table gives that
    /// rd's shape. This is the end of this Plugin, once the call it
    /// was asked inside has returned.
    ///
    /// # Errors
    /// What the call says.
    pub fn opens(
        &self,
        ctx: &dyn Calls,
        target: Rd,
        plugin: &str,
    ) -> Result<(), Error> {
        let ask = open::Ask {
            target,
            plugin: String::from(plugin),
            name: String::new(),
            line: 0,
            locator: String::new(),
        };
        self.asks(ctx, ask)
    }

    /// Pass the complete declared open request to the Client.
    ///
    /// Unlike [`Self::opens`], this preserves the intended filename
    /// for an absent source, the requested starting line and the
    /// locator the region is to land on.
    ///
    /// ```no_run
    /// use reovim_client_api::{NONE, open};
    /// use reovim_client_region::Region;
    /// use reovim_kernel_interface::{Calls, Error};
    /// fn open_new(ctx: &dyn Calls) -> Result<(), Error> {
    ///     Region::of(ctx)?.asks(ctx, open::Ask {
    ///         target: NONE, plugin: String::new(),
    ///         name: "notes/new.md".into(), line: 0,
    ///         locator: String::new(),
    ///     })
    /// }
    /// ```
    ///
    /// # Errors
    /// The open, request or handle close failure.
    pub fn asks(
        &self,
        mut ctx: &dyn Calls,
        ask: open::Ask,
    ) -> Result<(), Error> {
        let h = ctx.open(self.open, Rights::WRITE)?;
        let asked = open::Call(&mut ctx, h).open(ask);
        ops::close(ctx, h)?;
        asked
    }

    /// The region back to what it showed before this Plugin.
    ///
    /// # Errors
    /// As [`Self::opens`].
    pub fn backs(&self, mut ctx: &dyn Calls) -> Result<(), Error> {
        let h = ctx.open(self.open, Rights::WRITE)?;
        let asked = open::Call(&mut ctx, h).back();
        ops::close(ctx, h)?;
        asked
    }

    /// The code the Client leaves with.
    ///
    /// # Errors
    /// What the write says.
    pub fn ends(&self, ctx: &dyn Calls, code: u8) -> Result<(), Error> {
        ops::put(ctx, self.exit, format!("{code}").into_bytes()).map(|_| ())
    }
}

/// The `view` cell a Plugin serves and the region it holds: the head
/// of every Plugin over a region of `/self/dev`, whose own state then
/// holds none of the Client's and is free at every op.
#[derive(Debug, Default)]
pub struct Surface {
    region: OnceCell<Region>,
    frames: RefCell<Vec<u8>>,
    watches: RefCell<BTreeMap<Rd, Handle>>,
    cursor: Cell<Option<u64>>,
}

impl Surface {
    /// Attach this Plugin's View as a chrome region and bind its cells.
    /// The supplied declarations are reported before binding. The host
    /// owns the binding and removes it when the Plugin unloads.
    ///
    /// ```no_run
    /// use reovim_client_region::Surface;
    /// use reovim_kernel_interface::{Calls, Error, Rd};
    /// fn attach(ctx: &dyn Calls, home: Rd) -> Result<Rd, Error> {
    ///     Surface::default().attach(ctx, home, "statusline", &[])
    /// }
    /// ```
    ///
    /// # Errors
    /// Invalid role/View, an occupied role, or a failed cell binding.
    pub fn attach(
        &self,
        mut ctx: &dyn Calls,
        home: Rd,
        role: &str,
        apis: &[Decl],
    ) -> Result<Rd, Error> {
        let view = ctx.register(DriverId(0), home, Some("view"))?;
        ctx.report(view, Flags::READ, apis)?;
        let rd = cell::resolve(ctx, ROOT, "/self/dev/regions")?;
        let h = ctx.open(rd, Rights::WRITE)?;
        let asked = regions::Call(&mut ctx, h)
            .attach(regions::Attachment { role: role.into(), view });
        ops::close(ctx, h)?;
        let root = asked?;
        let at = |name| cell::resolve(ctx, root, name);
        let region = Region {
            consumer: false,
            keyboard: ctx.open(at("input/keyboard")?, Rights::READ)?,
            cwd: cell::resolve(ctx, ROOT, "/self/dev/cwd")?,
            ask: at("ask")?,
            size: at("size")?,
            open: cell::resolve(ctx, ROOT, "/self/dev/open")?,
            exit: cell::resolve(ctx, ROOT, "/self/dev/exit")?,
        };
        self.region.set(region).map_err(|_| Error::Busy)?;
        Ok(view)
    }

    /// `view` registered under `home` and reported READ, and the cells
    /// of `/self/dev` found; the answer is that cell's rd.
    ///
    /// # Errors
    /// What the Client says; `Invalid` where there is no `/self/dev`,
    /// which is a Client this Plugin is not for.
    pub fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<Rd, Error> {
        self.started(ctx, home, Region::of(ctx)?)
    }

    /// Publish a View bound to an explicit window; no focus change.
    ///
    /// ```no_run
    /// # use reovim_client_region::Surface;
    /// # use reovim_kernel_interface::{Calls, Error, Rd};
    /// fn start(ctx: &dyn Calls, home: Rd, window: Rd) -> Result<Rd, Error> {
    ///     Surface::default().start_at(ctx, home, window)
    /// }
    /// ```
    ///
    /// # Errors
    /// A failed binding or View registration; Busy if already bound.
    pub fn start_at(
        &self,
        ctx: &dyn Calls,
        home: Rd,
        window: Rd,
    ) -> Result<Rd, Error> {
        self.started(ctx, home, Region::at(ctx, window)?)
    }

    fn started(
        &self,
        ctx: &dyn Calls,
        home: Rd,
        region: Region,
    ) -> Result<Rd, Error> {
        if self.region.get().is_some() {
            let _ = region.close(ctx);
            return Err(Error::Busy);
        }
        let view = match new_view(ctx, home) {
            Ok(view) => view,
            Err(error) => {
                let _ = region.close(ctx);
                return Err(error);
            }
        };
        self.region.set(region).map_err(|_| Error::Busy)?;
        Ok(view)
    }

    /// Release the handles of a detached window without unloading its
    /// Module. The View Resource is removed by its owning context.
    ///
    /// ```no_run
    /// # use reovim_client_region::Surface;
    /// # use reovim_kernel_interface::{Calls, Error};
    /// fn close(surface: &Surface, ctx: &dyn Calls) -> Result<(), Error> {
    ///     surface.close(ctx)
    /// }
    /// ```
    ///
    /// # Errors
    /// The first handle close failure; all retained watches are attempted.
    pub fn close(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let watches = core::mem::take(&mut *self.watches.borrow_mut());
        let mut result = Ok(());
        for h in watches.into_values() {
            let closed = ops::close(ctx, h);
            result = result.and(closed);
        }
        let closed = self.region()?.close(ctx);
        result.and(closed)
    }

    /// Watch a dependency once; unload closes the retained handle.
    ///
    /// ```no_run
    /// # use reovim_client_region::Surface;
    /// # use reovim_kernel_interface::{Calls, Error, Rd};
    /// fn watch(s: &Surface, ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
    ///     s.watch(ctx, rd)
    /// }
    /// ```
    ///
    /// # Errors
    /// The dependency's open/watch failure.
    pub fn watch(&self, ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        if !self.watches.borrow().contains_key(&rd) {
            let h = ops::watch(ctx, rd)?;
            self.watches.borrow_mut().insert(rd, h);
        }
        Ok(())
    }

    /// Whether dependencies changed since the previous read, or this
    /// is the first read. Gaps invalidate all cached presentation.
    ///
    /// ```no_run
    /// # use reovim_client_region::Surface;
    /// # use reovim_kernel_interface::{Calls, Error};
    /// fn changed(s: &Surface, ctx: &dyn Calls) -> Result<bool, Error> {
    ///     s.changed(ctx)
    /// }
    /// ```
    ///
    /// # Errors
    /// The event cursor read failure.
    pub fn changed(&self, ctx: &dyn Calls) -> Result<bool, Error> {
        let first = self.cursor.get().is_none();
        let (events, cursor) = ops::since(ctx, self.cursor.get().unwrap_or(0))?;
        self.cursor.set(Some(cursor));
        let changed = events.iter().any(|event| {
            event.kind == Kind::Overflow
                || self.watches.borrow().contains_key(&event.rd)
        });
        for event in events.iter().filter(|event| event.kind == Kind::Gone) {
            self.forgotten(ctx, event.rd);
        }
        Ok(first || changed)
    }

    fn forgotten(&self, ctx: &dyn Calls, rd: Rd) {
        let h = self.watches.borrow_mut().remove(&rd);
        if let Some(h) = h {
            ops::shut(ctx, &[h]);
        }
    }

    /// The cells of `/self/dev` this Plugin holds.
    ///
    /// # Errors
    /// `Closed` before [`Self::start`] has found them.
    pub fn region(&self) -> Result<&Region, Error> {
        self.region.get().ok_or(Error::Closed)
    }

    /// The `Driver::read` of the `view` cell: one whole read is one
    /// frame. The read at 0 runs `frame` and keeps what it answered;
    /// every read past those bytes serves their tail, so the reader
    /// gets one View and then the empty read that ends it.
    pub fn read<F>(&self, at: u64, len: usize, frame: F) -> Reply<Vec<u8>>
    where
        F: FnOnce() -> Result<Vec<u8>, Error>,
    {
        self.framed(at, len, frame).into()
    }

    fn framed<F>(&self, at: u64, len: usize, frame: F) -> Result<Vec<u8>, Error>
    where
        F: FnOnce() -> Result<Vec<u8>, Error>,
    {
        if at == 0 {
            // The borrow is taken only once the frame has answered: a
            // frame reads cells of its own and may not find this one
            // held.
            let shown = frame()?;
            *self.frames.borrow_mut() = shown;
        }
        Ok(part(&self.frames.borrow(), at, len))
    }
}

/// The draft over `source`, or over nothing: the Client's own copy of
/// a Buffer, which every Plugin that shows text opens this one way.
///
/// The caller resolved `source`, as [`buffers::Api::open`] takes an
/// rd; a source a draft is already over answers that draft.
///
/// # Errors
/// What the Client says; `Invalid` where there is no
/// `/self/dev/buffers`, which is a Client this Plugin is not for.
pub fn drafted(mut ctx: &dyn Calls, source: Option<Rd>) -> Result<Rd, Error> {
    let list = cell::resolve(ctx, ROOT, "/self/dev/buffers")?;
    let h = ctx.open(list, Rights::WRITE)?;
    let mut call = buffers::Call(&mut ctx, h);
    let draft = match source {
        Some(source) => call.open(source),
        None => call.scratch(),
    };
    ops::close(ctx, h)?;
    draft
}

/// A count the Client gave, as far as this machine counts.
#[must_use]
pub fn count(n: u64) -> usize {
    usize::try_from(n).unwrap_or(usize::MAX)
}

fn new_view(ctx: &dyn Calls, home: Rd) -> Result<Rd, Error> {
    let view = ctx.register(DriverId(0), home, Some("view"))?;
    if let Err(error) = ctx.report(view, Flags::READ, &[]) {
        let _ = ctx.unregister(view);
        return Err(error);
    }
    Ok(view)
}
