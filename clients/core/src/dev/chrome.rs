//! Region bindings and completed editing-window facts.

use super::{
    Calls, Dev, DriverId, Error, Flags, Handle, Held, Kind, NONE, PanePart, Rd,
    Rights, Stream, String, Vec, VecDeque, decode, encode, ops, part, regions,
    window,
};
use reovim_client_api::chrome::{keymap, notification, view_options, whichkey};
use reovim_client_api::resolver::{self, Input};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Part {
    Dir,
    Ask,
    Size,
    View,
    Keyboard,
}

pub(super) struct Bar {
    role: String,
    view: Rd,
    held: Handle,
    size: window::Size,
    pub(super) keys: Stream,
}

impl regions::Api for Dev {
    fn route(
        &self,
        mut ctx: &dyn Calls,
        _: Rd,
        input: Input,
    ) -> Result<bool, Error> {
        let s = self.state.borrow();
        let Some(root) = s.focus else { return Ok(false) };
        let view = s.bars.get(&root).ok_or(Error::Gone)?.view;
        drop(s);
        let _: window::View = decode(&ops::bytes(ctx, view)?)?;
        if self.state.borrow().focus != Some(root) {
            return Ok(false);
        }
        let h = ctx.open(view, Rights::READ)?;
        let result = resolver::Call(&mut ctx, h).resolve(input);
        ops::close(ctx, h)?;
        if result? != resolver::Outcome::Nothing {
            return Err(Error::Invalid);
        }
        Ok(true)
    }

    fn attach(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        args: regions::Attachment,
    ) -> Result<Rd, Error> {
        if !matches!(
            args.role.as_str(),
            "bufferline"
                | "statusline"
                | "minibuffer"
                | "notification"
                | "picker"
                | "whichkey"
        ) || !ops::info(ctx, args.view)?.flags.contains(Flags::READ)
        {
            return Err(Error::Invalid);
        }
        if let Some(root) = self.reattached(ctx, &args)? {
            return Ok(root);
        }
        let h = ctx.open(args.view, Rights::READ)?;
        self.attached(ctx, &args, h).inspect_err(|_| ops::shut(ctx, &[h]))
    }

    fn focus(&self, _: &dyn Calls, _: Rd, view: Rd) -> Result<(), Error> {
        if view == NONE {
            self.state.borrow_mut().focus = None;
            return Ok(());
        }
        let mut s = self.state.borrow_mut();
        let root = s
            .bars
            .iter()
            .find_map(|(root, bar)| {
                (bar.view == view
                    && matches!(bar.role.as_str(), "minibuffer" | "picker"))
                .then_some(*root)
            })
            .ok_or(Error::Invalid)?;
        if s.focus.is_some_and(|focused| focused != root) {
            return Err(Error::Busy);
        }
        s.focus = Some(root);
        Ok(())
    }
}

impl Dev {
    pub(super) fn snapshot(
        &self,
        ctx: &dyn Calls,
        window: Rd,
        bytes: &[u8],
    ) -> Result<(), Error> {
        let mut s = self.state.borrow_mut();
        if s.pane(window)?.current == bytes {
            return Ok(());
        }
        s.pane_mut(window)?.current = bytes.to_vec();
        let changed = s.cells.iter().find_map(|(rd, held)| {
            (*held == Held::Within(window, PanePart::Current)).then_some(*rd)
        });
        drop(s);
        changed.map_or(Ok(()), |rd| ctx.changed(rd, Kind::Modify))
    }

    pub(super) fn bind_context(
        &self,
        ctx: &dyn Calls,
        window: Rd,
    ) -> Result<(), Error> {
        let view = self
            .state
            .borrow()
            .pane(window)?
            .region
            .as_ref()
            .map(|region| region.rd)
            .ok_or(Error::Closed)?;
        let home = ops::parent(ctx, view)?;
        let at = |name| optional(ctx, home, name);
        let context = regions::Context {
            mode: at("mode")?,
            pending: at("pending")?,
            recording: at("recording")?,
            search: at("searching")?,
            keymap: declared(ctx, home, "keymap", keymap::hash())?,
            options: declared(ctx, home, "options", view_options::hash())?,
        };
        let mut s = self.state.borrow_mut();
        if s.pane(window)?.context == context {
            return Ok(());
        }
        s.pane_mut(window)?.context = context;
        let changed = s.cells.iter().find_map(|(rd, held)| {
            (*held == Held::Within(window, PanePart::Context)).then_some(*rd)
        });
        drop(s);
        changed.map_or(Ok(()), |rd| ctx.changed(rd, Kind::Modify))
    }

    fn reattached(
        &self,
        ctx: &dyn Calls,
        args: &regions::Attachment,
    ) -> Result<Option<Rd>, Error> {
        let s = self.state.borrow();
        let existing = s
            .bars
            .iter()
            .find_map(|(root, bar)| (bar.view == args.view).then_some(*root));
        if s.bars
            .iter()
            .any(|(root, bar)| bar.role == args.role && Some(*root) != existing)
        {
            return Err(Error::Busy);
        }
        drop(s);
        let same = existing
            .and_then(|root| {
                self.state
                    .borrow()
                    .bars
                    .get(&root)
                    .map(|bar| bar.role == args.role)
            })
            .unwrap_or(false);
        if same {
            return Ok(existing);
        }
        if let Some(root) = existing {
            let apis = deadline_declaration(ctx, args.view, &args.role)?;
            let bound = ops::lookup(ctx, root, "view")?;
            ctx.report(bound, Flags::READ, &apis)?;
            ctx.name(root, Some(&args.role))?;
            self.state
                .borrow_mut()
                .bars
                .get_mut(&root)
                .ok_or(Error::Gone)?
                .role
                .clone_from(&args.role);
        }
        Ok(existing)
    }

    fn attached(
        &self,
        ctx: &dyn Calls,
        args: &regions::Attachment,
        held: Handle,
    ) -> Result<Rd, Error> {
        let home = self.state.borrow().home.ok_or(Error::Closed)?;
        let parent = ops::lookup(ctx, home, "regions")?;
        let root = ctx.register(DriverId(0), parent, Some(&args.role))?;
        let bar = Bar {
            role: args.role.clone(),
            view: args.view,
            held,
            size: window::Size { cols: 80, rows: 1 },
            keys: Stream { held: VecDeque::new(), first: 0 },
        };
        self.state.borrow_mut().bars.insert(root, bar);
        self.bound(ctx, root, args.view).inspect_err(|_| {
            let _ = self.detach(ctx, root);
        })?;
        Ok(root)
    }

    fn bound(&self, ctx: &dyn Calls, root: Rd, owner: Rd) -> Result<(), Error> {
        let read = (Flags::READ, &[][..]);
        let rw = (Flags::READ.union(Flags::WRITE), &[][..]);
        ctx.report(root, Flags::READ.union(Flags::CONTAINER), &[])?;
        self.state
            .borrow_mut()
            .cells
            .insert(root, Held::Attached(root, Part::Dir));
        self.add(ctx, root, "ask", read, Held::Attached(root, Part::Ask))?;
        self.add(ctx, root, "size", rw, Held::Attached(root, Part::Size))?;
        let role = self
            .state
            .borrow()
            .bars
            .get(&root)
            .map(|bar| bar.role.clone())
            .ok_or(Error::Gone)?;
        let apis = deadline_declaration(ctx, owner, &role)?;
        self.add(
            ctx,
            root,
            "view",
            (Flags::READ, &apis),
            Held::Attached(root, Part::View),
        )?;
        let input = self.add(
            ctx,
            root,
            "input",
            (Flags::READ.union(Flags::CONTAINER), &[]),
            Held::Attached(root, Part::Dir),
        )?;
        self.add(
            ctx,
            input,
            "keyboard",
            read,
            Held::Attached(root, Part::Keyboard),
        )?;
        self.state.borrow_mut().retaining = Some(root);
        let held = self.host.upgrade().ok_or(Error::Gone)?.hold(owner, root);
        self.state.borrow_mut().retaining = None;
        held.map(drop)
    }

    pub(super) fn detach(
        &self,
        ctx: &dyn Calls,
        root: Rd,
    ) -> Result<(), Error> {
        let mut s = self.state.borrow_mut();
        let Some(bar) = s.bars.remove(&root) else { return Ok(()) };
        if s.focus == Some(root) {
            s.focus = None;
        }
        s.cells.retain(
            |_, held| !matches!(held, Held::Attached(rd, _) if *rd == root),
        );
        drop(s);
        ops::shut(ctx, &[bar.held]);
        ctx.unregister(root)
    }

    pub(super) fn bar_read(
        &self,
        ctx: &dyn Calls,
        h: u64,
        root: Rd,
        kind: Part,
        at: u64,
        len: usize,
    ) -> Result<Vec<u8>, Error> {
        let s = self.state.borrow();
        let bar = s.bars.get(&root).ok_or(Error::Gone)?;
        let bytes = match kind {
            Part::Size => encode(&bar.size),
            Part::Ask => encode(&s.pane(s.model.active.focused)?.ask),
            Part::View => {
                let held = bar.held;
                drop(s);
                return ops::read(
                    ctx,
                    held,
                    at,
                    u32::try_from(len).unwrap_or(u32::MAX),
                );
            }
            Part::Keyboard => {
                drop(s);
                return self.bar_pressed(h, root, len);
            }
            Part::Dir => return Err(Error::Unsupported),
        };
        Ok(part(&bytes, at, len))
    }

    fn bar_pressed(
        &self,
        h: u64,
        root: Rd,
        len: usize,
    ) -> Result<Vec<u8>, Error> {
        let mut s = self.state.borrow_mut();
        let place = s.handles.get(&h).ok_or(Error::Invalid)?.at;
        let bar = s.bars.get(&root).ok_or(Error::Gone)?;
        let (place, press) = bar.keys.at(place).ok_or(Error::Busy)?;
        let bytes = encode(&press);
        if len < bytes.len() {
            return Err(Error::Invalid);
        }
        s.handles.get_mut(&h).ok_or(Error::Invalid)?.at = place + 1;
        Ok(bytes)
    }

    pub(super) fn bar_write(
        &self,
        ctx: &dyn Calls,
        root: Rd,
        part: Part,
        rd: Rd,
        at: u64,
        bytes: &[u8],
    ) -> Result<usize, Error> {
        if part != Part::Size || at != 0 {
            return Err(Error::Invalid);
        }
        let size = decode(bytes)?;
        self.state.borrow_mut().bars.get_mut(&root).ok_or(Error::Gone)?.size =
            size;
        ctx.changed(rd, Kind::Modify)?;
        Ok(bytes.len())
    }
}

fn optional(ctx: &dyn Calls, home: Rd, name: &str) -> Result<Rd, Error> {
    match ops::lookup(ctx, home, name) {
        Ok(rd) => Ok(rd),
        Err(Error::Invalid) => Ok(NONE),
        Err(error) => Err(error),
    }
}

impl Dev {
    pub(super) fn bar_deadline(
        &self,
        mut ctx: &dyn Calls,
        root: Rd,
        api: super::Hash,
        method: u16,
        input: &[u8],
    ) -> Result<Vec<u8>, Error> {
        if method != 0 || !input.is_empty() {
            return Err(Error::Unsupported);
        }
        let state = self.state.borrow();
        let bar = state.bars.get(&root).ok_or(Error::Gone)?;
        let allowed = (bar.role == "notification"
            && api == notification::hash())
            || (bar.role == "whichkey" && api == whichkey::hash());
        if !allowed {
            return Err(Error::Unsupported);
        }
        let h = bar.held;
        drop(state);
        let deadline = if api == notification::hash() {
            notification::Call(&mut ctx, h).deadline()?
        } else {
            whichkey::Call(&mut ctx, h).deadline()?
        };
        Ok(encode(&deadline))
    }
}

fn deadline_declaration(
    ctx: &dyn Calls,
    view: Rd,
    role: &str,
) -> Result<Vec<super::Decl>, Error> {
    let declaration = match role {
        "notification" => notification::decl(),
        "whichkey" => whichkey::decl(),
        _ => return Ok(Vec::new()),
    };
    if ops::info(ctx, view)?.apis.contains(&declaration.hash()) {
        return Ok(alloc::vec![declaration]);
    }
    Ok(Vec::new())
}

fn declared(
    ctx: &dyn Calls,
    home: Rd,
    name: &str,
    api: reovim_kernel_interface::Hash,
) -> Result<Rd, Error> {
    let rd = optional(ctx, home, name)?;
    if rd == NONE || ops::info(ctx, rd)?.apis.contains(&api) {
        return Ok(rd);
    }
    Ok(NONE)
}
