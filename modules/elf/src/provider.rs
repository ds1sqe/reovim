//! Root leases own source watches; child handles never extend a lease.

use crate::{
    Elf, Part, View, elf, header, input::Input, presentation, sections,
    source_view, symbols,
};
use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::string::ToString;
use alloc::vec::Vec;
use reovim_kernel_interface::{
    Calls, Driver, DriverId, Error, Flags, Hash, Kind, Module, Rd, Reply,
    Rights, part,
};
use reovim_sdk::ops;
use reovim_text_api::{bytes, history};

const OPEN: Flags = Flags::READ.union(Flags::WRITE);
const ROOT: Flags = Flags::READ.union(Flags::CONTAINER);

fn coherent<T>(mut read: impl FnMut() -> Result<T, Error>) -> Result<T, Error> {
    for _ in 0..3 {
        match read() {
            Err(Error::Stale) => {}
            result => return result,
        }
    }
    Err(Error::Busy)
}

impl Elf {
    fn registered(&self, ctx: &dyn Calls, source: Rd) -> Result<Rd, Error> {
        let apis = ops::info(ctx, source)?.apis;
        if ![bytes::hash(), history::hash()]
            .iter()
            .all(|api| apis.contains(api))
        {
            return Err(Error::Unsupported);
        }
        let h = ops::watch(ctx, source)?;
        let valid = coherent(|| {
            let input = Input::new(ctx, h)?;
            header::header(&input)?;
            input.fence()
        });
        let _ = ops::close(ctx, h);
        valid?;
        let (home, name) = {
            let mut state = self.state.borrow_mut();
            state.made = state.made.checked_add(1).ok_or(Error::NoSpace)?;
            (state.home.ok_or(Error::Gone)?, state.made.to_string())
        };
        let rd = ctx.register(DriverId(0), home, Some(&name))?;
        self.state.borrow_mut().views.insert(
            rd,
            View {
                source,
                held: None,
                readers: 0,
                cursor: 0,
                texts: BTreeMap::new(),
            },
        );
        self.state.borrow_mut().nodes.insert(rd, (rd, Part::Root));
        self.children(ctx, rd).inspect_err(|_| {
            let _ = self.retired(ctx, rd);
        })?;
        Ok(rd)
    }

    fn children(&self, ctx: &dyn Calls, root: Rd) -> Result<(), Error> {
        ctx.report(root, ROOT, &self.decls[1..])?;
        for (name, part) in [
            ("source", Part::Source),
            ("header", Part::Header),
            ("sections", Part::Sections),
            ("symbols", Part::Symbols),
        ] {
            let rd = ctx.register(DriverId(0), root, Some(name))?;
            self.state.borrow_mut().nodes.insert(rd, (root, part));
            ctx.report(rd, Flags::READ, &[])?;
        }
        Ok(())
    }

    fn opened(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        rights: Rights,
    ) -> Result<u64, Error> {
        let cookie = {
            let mut state = self.state.borrow_mut();
            state.cookie = state.cookie.checked_add(1).ok_or(Error::NoSpace)?;
            state.cookie
        };
        let reader = rights.contains(Rights::READ);
        let node = self.state.borrow().nodes.get(&rd).copied();
        if let Some((root, part)) = node {
            self.acquired(ctx, root, part, reader)?;
        } else if self.state.borrow().opener != Some(rd) {
            return Err(Error::Gone);
        }
        let mut state = self.state.borrow_mut();
        state.handles.insert(
            cookie,
            (rd, reader && node.is_some_and(|(_, part)| part == Part::Root)),
        );
        Ok(cookie)
    }

    fn acquired(
        &self,
        ctx: &dyn Calls,
        root: Rd,
        part: Part,
        reader: bool,
    ) -> Result<(), Error> {
        let (source, first) = {
            let state = self.state.borrow();
            let view = state.views.get(&root).ok_or(Error::Gone)?;
            (view.source, view.readers == 0)
        };
        if first && part != Part::Root {
            return Err(Error::Gone);
        }
        if !reader {
            return Ok(());
        }
        let held = first.then(|| ops::watch(ctx, source)).transpose()?;
        let mut state = self.state.borrow_mut();
        let view = state.views.get_mut(&root).ok_or(Error::Gone)?;
        view.held = held.or(view.held);
        view.readers += usize::from(part == Part::Root);
        Ok(())
    }

    fn rd(&self, cookie: u64) -> Result<Rd, Error> {
        self.state.borrow().handles.get(&cookie).map(|h| h.0).ok_or(Error::Gone)
    }

    fn retired(&self, ctx: &dyn Calls, root: Rd) -> Result<(), Error> {
        let view = self.state.borrow_mut().views.remove(&root);
        self.state.borrow_mut().nodes.retain(|_, node| node.0 != root);
        if let Some(h) = view.and_then(|view| view.held) {
            let _ = ops::close(ctx, h);
        }
        ctx.unregister(root)
    }

    fn closed(&self, ctx: &dyn Calls, cookie: u64) -> Result<(), Error> {
        let retire = released(&mut self.state.borrow_mut(), cookie);
        retire.map_or(Ok(()), |rd| self.retired(ctx, rd))
    }

    fn observed(&self, ctx: &dyn Calls, root: Rd) -> Result<(), Error> {
        let (source, cursor) = {
            let state = self.state.borrow();
            let view = state.views.get(&root).ok_or(Error::Gone)?;
            (view.source, view.cursor)
        };
        let (events, cursor) = ops::since(ctx, cursor)?;
        if events.iter().any(|e| e.rd == source && e.kind == Kind::Gone) {
            let _ = self.retired(ctx, root);
            return Err(Error::Gone);
        }
        let dirty = events.iter().any(|e| {
            e.kind == Kind::Overflow
                || (e.rd == source && e.kind == Kind::Modify)
        });
        let mut state = self.state.borrow_mut();
        let view = state.views.get_mut(&root).ok_or(Error::Gone)?;
        view.cursor = cursor;
        if !dirty {
            return Ok(());
        }
        view.texts.clear();
        let nodes: Vec<_> = state
            .nodes
            .iter()
            .filter_map(|(rd, node)| (node.0 == root).then_some(*rd))
            .collect();
        drop(state);
        for rd in nodes {
            ctx.changed(rd, Kind::Modify)?;
        }
        Ok(())
    }

    fn query<T>(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        expected: Option<u64>,
        read: impl FnOnce(
            &Input<'_>,
            &elf::Header,
            &header::Layout,
        ) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let root = self
            .state
            .borrow()
            .nodes
            .get(&rd)
            .map(|node| node.0)
            .ok_or(Error::Gone)?;
        self.observed(ctx, root)?;
        let h = self
            .state
            .borrow()
            .views
            .get(&root)
            .and_then(|v| v.held)
            .ok_or(Error::Closed)?;
        let input = Input::new(ctx, h)?;
        expected_revision(input.snapshot.revision, expected)?;
        let (header, layout) = header::header(&input)?;
        let answer = read(&input, &header, &layout)?;
        input.fence()?;
        Ok(answer)
    }

    fn text(&self, ctx: &dyn Calls, rd: Rd) -> Result<Rc<Vec<u8>>, Error> {
        coherent(|| self.text_once(ctx, rd))
    }

    fn text_once(&self, ctx: &dyn Calls, rd: Rd) -> Result<Rc<Vec<u8>>, Error> {
        self.query(ctx, rd, None, |input, h, layout| {
            self.projected(rd, input, h, layout)
        })
    }

    fn projected(
        &self,
        rd: Rd,
        input: &Input<'_>,
        h: &elf::Header,
        layout: &header::Layout,
    ) -> Result<Rc<Vec<u8>>, Error> {
        let (root, part) =
            self.state.borrow().nodes.get(&rd).copied().ok_or(Error::Gone)?;
        let cached = self
            .state
            .borrow()
            .views
            .get(&root)
            .and_then(|v| v.texts.get(&rd))
            .filter(|text| text.0 == h.revision)
            .map(|text| text.1.clone());
        if let Some(text) = cached {
            return Ok(text);
        }
        let source =
            self.state.borrow().views.get(&root).ok_or(Error::Gone)?.source;
        let text = Rc::new(presentation::text(input, h, layout, part, source)?);
        input.fence()?;
        self.state
            .borrow_mut()
            .views
            .get_mut(&root)
            .ok_or(Error::Gone)?
            .texts
            .insert(rd, (h.revision, text.clone()));
        Ok(text)
    }

    fn called(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        api: Hash,
        number: u16,
        input: &[u8],
    ) -> Result<Vec<u8>, Error> {
        if api == source_view::hash() {
            source_view::dispatch(self, ctx, rd, number, input)
        } else {
            elf::dispatch(self, ctx, rd, number, input)
        }
    }
}

impl source_view::Api for Elf {
    fn open(&self, ctx: &dyn Calls, _: Rd, source: Rd) -> Result<Rd, Error> {
        self.registered(ctx, source)
    }
}

impl elf::Api for Elf {
    fn header(&self, ctx: &dyn Calls, rd: Rd) -> Result<elf::Header, Error> {
        coherent(|| self.query(ctx, rd, None, |_, h, _| Ok(h.clone())))
    }

    fn sections(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        page: elf::Page,
    ) -> Result<elf::Sections, Error> {
        self.query(ctx, rd, Some(page.expected), |input, h, layout| {
            sections::records(input, h, layout, &page)
        })
    }

    fn symbols(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        page: elf::SymbolPage,
    ) -> Result<elf::Symbols, Error> {
        self.query(ctx, rd, Some(page.expected), |input, h, layout| {
            symbols::records(input, h, layout, &page)
        })
    }
}

impl Module for Elf {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let rd = ctx.register(DriverId(0), home, Some("open"))?;
        ctx.report(rd, OPEN, &self.decls[..1])?;
        let mut state = self.state.borrow_mut();
        state.home = Some(home);
        state.opener = Some(rd);
        Ok(())
    }
}

impl Driver for Elf {
    fn open(&self, ctx: &dyn Calls, rd: Rd, rights: Rights) -> Reply<u64> {
        self.opened(ctx, rd, rights).into()
    }

    fn lookup(&self, _: &dyn Calls, rd: Rd, name: &str) -> Reply<Rd> {
        if name.is_empty() && self.state.borrow().views.contains_key(&rd) {
            return Reply::ok(rd);
        }
        Reply::err(Error::Gone)
    }

    fn read(
        &self,
        ctx: &dyn Calls,
        h: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        self.rd(h)
            .and_then(|rd| self.text(ctx, rd))
            .map(|text| part(&text, at, len))
            .into()
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        h: u64,
        api: Hash,
        number: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        self.rd(h)
            .and_then(|rd| self.called(ctx, rd, api, number, input))
            .into()
    }

    fn close(&self, ctx: &dyn Calls, h: u64) -> Reply<()> {
        self.closed(ctx, h).into()
    }
}

fn released(state: &mut crate::State, cookie: u64) -> Option<Rd> {
    let (rd, root) = state.handles.remove(&cookie)?;
    let view = state.views.get_mut(&rd).filter(|_| root)?;
    view.readers -= 1;
    (view.readers == 0).then_some(rd)
}

const fn expected_revision(
    actual: u64,
    expected: Option<u64>,
) -> Result<(), Error> {
    match expected {
        Some(0) => Err(Error::Invalid),
        Some(revision) if revision != actual => Err(Error::Stale),
        _ => Ok(()),
    }
}
