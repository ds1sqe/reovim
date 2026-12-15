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
    Window,
}

pub(super) struct Bar {
    role: String,
    pub(super) window: Option<Rd>,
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
        self.bind_kind(ctx, window, at("kind")?)?;
        let context = regions::Context {
            mode: at("mode")?,
            pending: at("pending")?,
            recording: at("recording")?,
            search: at("searching")?,
            keymap: declared(ctx, home, "keymap", keymap::hash())?,
            options: declared(ctx, home, "options", view_options::hash())?,
            folds: declared(
                ctx,
                home,
                "folds",
                reovim_client_api::folds::hash(),
            )?,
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

    // Forward the owner's live cell. A region without a kind must not
    // inherit one from the previous owner of this window.
    fn bind_kind(
        &self,
        ctx: &dyn Calls,
        window: Rd,
        source: Rd,
    ) -> Result<(), Error> {
        let old = self.state.borrow().pane(window)?.kind;
        let next = match (old, source == NONE) {
            (None, true) => return Ok(()),
            (Some((rd, _)), true) => {
                ctx.unregister(rd)?;
                self.state.borrow_mut().cells.remove(&rd);
                None
            }
            (Some((rd, _)), false) => Some((rd, source)),
            (None, false) => {
                let rd = self.add(
                    ctx,
                    window,
                    "kind",
                    (Flags::READ, &[]),
                    Held::Within(window, PanePart::Kind),
                )?;
                Some((rd, source))
            }
        };
        self.state.borrow_mut().pane_mut(window)?.kind = next;
        Ok(())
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
            let (flags, apis) = bar_declaration(ctx, args.view, &args.role)?;
            let bound = ops::lookup(ctx, root, "view")?;
            ctx.report(bound, flags, &apis)?;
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
            window: None,
            role: args.role.clone(),
            view: args.view,
            held,
            size: window::Size { cols: 80, rows: 1 },
            keys: Stream { held: VecDeque::new(), first: 0 },
        };
        self.state.borrow_mut().bars.insert(root, bar);
        self.float_attachment(ctx, root)
            .and_then(|_| self.bound(ctx, root, args.view))
            .inspect_err(|_| {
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
        self.add(
            ctx,
            root,
            "window",
            read,
            Held::Attached(root, Part::Window),
        )?;
        self.add(ctx, root, "size", rw, Held::Attached(root, Part::Size))?;
        let role = self
            .state
            .borrow()
            .bars
            .get(&root)
            .map(|bar| bar.role.clone())
            .ok_or(Error::Gone)?;
        let (flags, apis) = bar_declaration(ctx, owner, &role)?;
        self.add(
            ctx,
            root,
            "view",
            (flags, &apis),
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
        if let Some(window) = bar.window {
            self.retire_window(ctx, window)?;
            self.state.borrow_mut().model.revision += 1;
            self.notify_windows(ctx)?;
        }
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
            Part::Window => encode(&bar.window.unwrap_or(NONE)),
            Part::View => {
                drop(s);
                return self.bar_frame(ctx, root, at, len);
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
        let size: window::Size = decode(bytes)?;
        let mut state = self.state.borrow_mut();
        let bar = state.bars.get_mut(&root).ok_or(Error::Gone)?;
        bar.size = size.clone();
        // The drawer gets a row budget. Its float gets the used rows.
        let window = bar.window.filter(|_| bar.role != "whichkey");
        if let Some(window) = window.and_then(|rd| state.panes.get_mut(&rd)) {
            window.size = size;
        }
        drop(state);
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
    pub(super) fn bar_call(
        &self,
        mut ctx: &dyn Calls,
        root: Rd,
        api: super::Hash,
        method: u16,
        input: &[u8],
    ) -> Result<Vec<u8>, Error> {
        let state = self.state.borrow();
        let bar = state.bars.get(&root).ok_or(Error::Gone)?;
        let allowed = (bar.role == "notification"
            && api == notification::hash())
            || (bar.role == "whichkey" && api == whichkey::hash());
        if !allowed {
            return Err(Error::Unsupported);
        }
        let h = bar.held;
        let owner = bar.view;
        drop(state);
        if api == notification::hash() && method == 1 {
            let entry = decode(input)?;
            let h = ctx.open(owner, Rights::WRITE)?;
            let result = notification::Call(&mut ctx, h).remember(entry);
            ops::close(ctx, h)?;
            return result.map(|()| Vec::new());
        }
        if method != 0 || !input.is_empty() {
            return Err(Error::Unsupported);
        }
        let deadline = if api == notification::hash() {
            notification::Call(&mut ctx, h).deadline()?
        } else {
            whichkey::Call(&mut ctx, h).deadline()?
        };
        Ok(encode(&deadline))
    }
}

fn bar_declaration(
    ctx: &dyn Calls,
    view: Rd,
    role: &str,
) -> Result<(Flags, Vec<super::Decl>), Error> {
    let read = (Flags::READ, Vec::new());
    let (flags, declaration) = match role {
        "notification" => {
            (Flags::READ.union(Flags::WRITE), notification::decl())
        }
        "whichkey" => (Flags::READ, whichkey::decl()),
        _ => return Ok(read),
    };
    if ops::info(ctx, view)?.apis.contains(&declaration.hash()) {
        return Ok((flags, alloc::vec![declaration]));
    }
    Ok(read)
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

impl Dev {
    fn float_attachment(
        &self,
        ctx: &dyn Calls,
        root: Rd,
    ) -> Result<Option<Rd>, Error> {
        let state = self.state.borrow();
        let bar = state.bars.get(&root).ok_or(Error::Gone)?;
        if !matches!(bar.role.as_str(), "picker" | "whichkey") {
            let previous = bar.window;
            drop(state);
            self.remove_float_attachment(ctx, root, previous)?;
            return Ok(None);
        }
        if let Some(window) =
            bar.window.filter(|rd| state.panes.contains_key(rd))
        {
            return Ok(Some(window));
        }
        let role = bar.role.clone();
        let parent = state.model.windows;
        let name = alloc::format!("{}", state.model.next);
        let ask = reovim_client_api::open::Ask {
            target: NONE,
            plugin: role.clone(),
            name: role.clone(),
            line: 0,
            locator: String::new(),
        };
        drop(state);
        let window = self.window_cells(ctx, parent, &name, ask)?;
        let mut state = self.state.borrow_mut();
        state.model.next += 1;
        state.pane_mut(window)?.bar = Some(root);
        state.bars.get_mut(&root).ok_or(Error::Gone)?.window = Some(window);
        state.model.floats.insert(
            window,
            reovim_client_api::windows::windows::Float {
                window,
                anchor: NONE,
                at: 0,
                corner: 2,
                row: 23,
                col: 0,
                width: 80,
                height: 1,
                z: if role == "picker" { 1000 } else { 500 },
                focusable: false,
                mouse: role == "picker",
            },
        );
        state.model.revision += 1;
        drop(state);
        self.notify_windows(ctx)?;
        self.attachment_changed(ctx, root)?;
        Ok(Some(window))
    }

    fn remove_float_attachment(
        &self,
        ctx: &dyn Calls,
        root: Rd,
        previous: Option<Rd>,
    ) -> Result<(), Error> {
        let Some(window) = previous else { return Ok(()) };
        self.state
            .borrow_mut()
            .bars
            .get_mut(&root)
            .ok_or(Error::Gone)?
            .window = None;
        self.retire_window(ctx, window)?;
        self.state.borrow_mut().model.revision += 1;
        self.notify_windows(ctx)?;
        self.attachment_changed(ctx, root)
    }

    fn attachment_changed(
        &self,
        ctx: &dyn Calls,
        root: Rd,
    ) -> Result<(), Error> {
        let cell = self.state.borrow().cells.iter().find_map(|(rd, held)| {
            (*held == Held::Attached(root, Part::Window)).then_some(*rd)
        });
        cell.map_or(Ok(()), |rd| ctx.changed(rd, Kind::Modify))
    }

    pub(super) fn window_size(
        &self,
        ctx: &dyn Calls,
        window: Rd,
        size: window::Size,
    ) -> Result<(), Error> {
        let mut state = self.state.borrow_mut();
        let pane = state.pane_mut(window)?;
        pane.size = size.clone();
        let Some(root) = pane.bar else { return Ok(()) };
        let bar = state.bars.get_mut(&root).ok_or(Error::Gone)?;
        if bar.role == "whichkey" {
            return Ok(());
        }
        bar.size = size;
        drop(state);
        let rd = ops::lookup(ctx, root, "size")?;
        ctx.changed(rd, Kind::Modify)
    }

    pub(super) fn bar_frame(
        &self,
        ctx: &dyn Calls,
        root: Rd,
        at: u64,
        len: usize,
    ) -> Result<Vec<u8>, Error> {
        let held = self.state.borrow().bars.get(&root).ok_or(Error::Gone)?.held;
        if at != 0 {
            return ops::read(
                ctx,
                held,
                at,
                u32::try_from(len).unwrap_or(u32::MAX),
            );
        }
        let window = self.float_attachment(ctx, root)?;
        let bytes = ops::whole(ctx, held)?;
        if let Some(window) = window {
            self.float_snapshot(ctx, window, &bytes)?;
        }
        Ok(part(&bytes, at, len))
    }

    fn float_snapshot(
        &self,
        ctx: &dyn Calls,
        window: Rd,
        bytes: &[u8],
    ) -> Result<(), Error> {
        let view: window::View = decode(bytes)?;
        let mut state = self.state.borrow_mut();
        let tab = state.model.tab;
        let pane = state.pane_mut(window)?;
        let old: Option<window::View> = decode(&pane.current).ok();
        let visibility =
            old.is_some_and(|old| old.over != NONE) != (view.over != NONE);
        let rebound = view.over != NONE && pane.tab != tab;
        if rebound {
            pane.tab = tab;
        }
        state.model.revision += u64::from(rebound || visibility);
        drop(state);
        self.snapshot(ctx, window, bytes)?;
        if rebound || visibility {
            self.notify_windows(ctx)?;
        }
        Ok(())
    }
}
