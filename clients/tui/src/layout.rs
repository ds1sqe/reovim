//! The drawer's row provider, installed by composition once per window.

mod facts;
mod pointer;
mod width;
pub use pointer::Projection;

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};
use reovim_client::Host;
use reovim_client_api::{
    NONE,
    chrome::{regions, rows, view_options},
    draft, window,
};
use reovim_kernel_interface::{
    Calls, Driver, DriverId, Error, Flags, Hash, Module, ModuleId, Rd, Reply,
    Rights,
};
use reovim_sdk::{decode, ops};
use reovim_text_api::{history, pages};

pub struct Layout {
    window: Rd,
    pub edits: RefCell<crate::edits::Window>,
    pub local: Cell<bool>,
    pub drawn_cursor: Cell<Option<(u64, u64)>>,
    pub top: Cell<usize>,
    pub left: Cell<usize>,
    focused_top: Cell<usize>,
    /// The top of the last scroll, and the first and last place that the
    /// cursor may have under it.
    room: Cell<[u64; 3]>,
    pub editing: Cell<bool>,
    pub signs: Cell<bool>,
    hint: Cell<(Rd, u64)>,
    projection: RefCell<Option<Projection>>,
    facts: RefCell<Option<Projection>>,
    mapping: Cell<u64>,
}

impl Layout {
    pub fn initial(&self, view: &window::View) -> usize {
        let hint = (view.over, view.top);
        if self.hint.get().0 != view.over {
            self.left.set(0);
            self.edits.borrow_mut().switch(view.over);
        }
        if self.hint.replace(hint) != hint {
            self.focused_top.set(super::at_of(view.top));
        }
        self.focused_top.get()
    }

    pub fn painted_top(&self, top: usize, focused: bool) {
        // A smaller passive pane may reveal its cursor without scrolling
        // the viewport the user will return to.
        self.top.set(top);
        if focused {
            self.focused_top.set(top);
        }
    }
}

struct Entry {
    rd: Rd,
    layout: Rc<Layout>,
}

pub struct Layouts {
    home: Cell<Rd>,
    module: Cell<Option<ModuleId>>,
    entries: RefCell<BTreeMap<Rd, Entry>>,
}

impl Layouts {
    pub fn install(host: &Host) -> Result<Rc<Self>, Error> {
        let layouts = Rc::new(Self {
            home: Cell::new(NONE),
            module: Cell::new(None),
            entries: RefCell::new(BTreeMap::new()),
        });
        let module = host.load(
            "tui-rows",
            layouts.clone(),
            alloc::vec![layouts.clone()],
        )?;
        layouts.module.set(Some(module));
        host.keeps("tui-rows");
        Ok(layouts)
    }

    pub fn get(&self, window: Rd) -> Option<Rc<Layout>> {
        self.entries.borrow().get(&window).map(|entry| entry.layout.clone())
    }

    pub fn window(&self, host: &Host, window: Rd) -> Result<Rc<Layout>, Error> {
        if let Some(layout) = self.get(window) {
            return Ok(layout);
        }
        let ctx = host.calls(self.module.get().ok_or(Error::Closed)?);
        let rd = ctx.register(
            DriverId(0),
            self.home.get(),
            Some(&format!("{}", window.0)),
        )?;
        let apis =
            [rows::decl(), reovim_client_api::windows::pointer_rows::decl()];
        if let Err(error) =
            ctx.report(rd, Flags::READ.union(Flags::WRITE), &apis)
        {
            ctx.unregister(rd)?;
            return Err(error);
        }
        let layout = Rc::new(Layout {
            window,
            edits: RefCell::default(),
            local: Cell::new(false),
            drawn_cursor: Cell::new(None),
            top: Cell::new(0),
            left: Cell::new(0),
            focused_top: Cell::new(0),
            room: Cell::new([u64::MAX, 0, 0]),
            editing: Cell::new(true),
            signs: Cell::new(false),
            hint: Cell::new((NONE, u64::MAX)),
            projection: RefCell::new(None),
            facts: RefCell::new(None),
            mapping: Cell::new(0),
        });
        if let Err(error) = bind_layout(host, window, rd) {
            ctx.unregister(rd)?;
            return Err(error);
        }
        self.entries
            .borrow_mut()
            .insert(window, Entry { rd, layout: layout.clone() });
        Ok(layout)
    }

    pub fn forget(&self, host: &Host, window: Rd) -> Result<(), Error> {
        let Some(entry) = self.entries.borrow_mut().remove(&window) else {
            return Ok(());
        };
        let ctx = host.calls(self.module.get().ok_or(Error::Closed)?);
        ctx.unregister(entry.rd)
    }
}

fn bind_layout(host: &Host, window: Rd, provider: Rd) -> Result<(), Error> {
    let own = host.own();
    let h = own.open(window, Rights::WRITE)?;
    let mut calls: &dyn Calls = &own;
    let result = window::Call(&mut calls, h).layout(provider);
    let closed = ops::close(&own, h);
    result.and(closed)
}

impl Module for Layouts {
    fn start(&self, _: &dyn Calls, home: Rd) -> Result<(), Error> {
        self.home.set(home);
        Ok(())
    }
}

impl Driver for Layouts {
    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        h: u64,
        api: Hash,
        method: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        let layout = self
            .entries
            .borrow()
            .values()
            .find(|entry| entry.rd == Rd(h))
            .map(|entry| entry.layout.clone());
        let Some(layout) = layout else { return Reply::err(Error::Gone) };
        if api == reovim_client_api::windows::pointer_rows::hash() {
            return reovim_client_api::windows::pointer_rows::dispatch(
                &*layout,
                ctx,
                Rd(h),
                method,
                input,
            )
            .into();
        }
        rows::dispatch(&*layout, ctx, Rd(h), method, input).into()
    }
}

impl rows::Api for Layout {
    fn advance(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        request: rows::Move,
    ) -> Result<rows::Position, Error> {
        let mut calls = ctx;
        let draft = ctx.open(request.over, Rights::READ)?;
        let result = self.moved(&mut calls, draft, &request);
        let _ = ops::close(ctx, draft);
        result
    }
}

impl Layout {
    fn move_text(
        &self,
        ctx: &dyn Calls,
        draft: reovim_kernel_interface::Handle,
        request: &rows::Move,
        height: usize,
    ) -> Result<(String, Option<super::paging::Window>), Error> {
        let count =
            super::at_of(request.delta.unsigned_abs()).saturating_add(height);
        let paged = ops::info(ctx, request.over)?.apis.contains(&pages::hash());
        let result = if paged {
            let view = window::View {
                over: request.over,
                top: self.top.get() as u64,
                cursor: request.at,
                shape: 0,
                spans: Vec::new(),
                status: String::new(),
            };
            let (page, text) = super::paging::read(ctx, draft, &view, count)?;
            (text, Some(page))
        } else {
            let text = String::from_utf8(ops::whole(ctx, draft)?)
                .map_err(|_| Error::Invalid)?;
            (text, None)
        };
        Ok(result)
    }

    fn moved(
        &self,
        ctx: &mut &dyn Calls,
        draft: reovim_kernel_interface::Handle,
        request: &rows::Move,
    ) -> Result<rows::Position, Error> {
        let zero = self.window;
        let spans = current_spans(*ctx, zero, request.over)?;
        let size: window::Size =
            decode(&ops::bytes(*ctx, ops::lookup(*ctx, zero, "size")?)?)?;
        let context: regions::Context =
            decode(&ops::bytes(*ctx, ops::lookup(*ctx, zero, "context")?)?)?;
        let values = values(*ctx, context.options)?;
        let current = revision(ctx, request.over, draft)?;
        if current != request.head {
            return Err(Error::Stale);
        }
        let count = super::at_of(size.rows);
        let (text, page) = self.move_text(*ctx, draft, request, count)?;
        let origin = page.as_ref().map_or(0, |page| page.origin);
        let at =
            super::at_of(request.at).checked_sub(origin).ok_or(Error::Stale)?;
        if !text.is_char_boundary(at) {
            return Err(Error::Invalid);
        }
        let columns = super::view_options::content_columns(
            super::at_of(size.cols).max(1),
            self.editing.get() && super::view_options::scrollbar(*ctx)?,
        );
        let gutter = super::view_options::gutter_width(
            &values,
            page.as_ref().map_or_else(
                || super::view_options::line_count(&text),
                |page| page.total,
            ),
            columns,
            self.signs.get(),
        );
        let width = columns - gutter;
        let folds = crate::folds::read(
            *ctx,
            self.window,
            request.over,
            request.head,
            Some(&text),
        )?;
        let reach =
            count.saturating_add(super::at_of(request.delta.unsigned_abs()));
        let range =
            crate::folds::surrounding(&text, at, reach, reach, &folds.items);
        let hidden = conceal(
            *ctx,
            request.over,
            range,
            self.window,
            origin,
            &spans,
            Some(self),
        )?;
        let virtuals =
            super::rows::read(*ctx, request.over, &text, range, self.window)?;
        let text = Rc::new(text);
        let top = self.top.get().saturating_sub(origin);
        let moved = request.delta.unsigned_abs();
        let rows = super::rows::build(
            &text,
            width,
            &values,
            &hidden,
            super::rows::Near::new(at, top, count, moved),
            range,
            (&virtuals, &folds.items),
        );
        let (cursor, want) =
            move_cursor(&rows, &text, at, request, page.as_ref())?;
        let first = super::rows::top(
            &rows,
            cursor,
            top,
            super::at_of(size.rows).max(1),
            super::at_of(values.scrolloff),
        );
        folds.validate(*ctx)?;
        if revision(ctx, request.over, draft)? != request.head
            || values != self::values(*ctx, context.options)?
            || size
                != decode(&ops::bytes(*ctx, ops::lookup(*ctx, zero, "size")?)?)?
            || context
                != decode(&ops::bytes(
                    *ctx,
                    ops::lookup(*ctx, zero, "context")?,
                )?)?
        {
            return Err(Error::Stale);
        }
        Ok(rows::Position {
            cursor: super::as64(cursor + origin),
            top: super::as64(
                super::rows::top_byte(&text, &rows[first]) + origin,
            ),
            want: request
                .want
                .first()
                .copied()
                .unwrap_or_else(|| super::as64(want)),
        })
    }
}

fn move_cursor(
    rows: &[super::rows::Row],
    text: &str,
    at: usize,
    request: &rows::Move,
    page: Option<&super::paging::Window>,
) -> Result<(usize, usize), Error> {
    let mut on = super::rows::drawn(rows, at);
    let column =
        super::rows::column(&rows[on], at, text[at..].starts_with('\t'));
    let want = request.want.first().map_or(column, |&want| super::at_of(want));
    // A motion that came to the rest of a cut character goes on from there.
    if want < column {
        on = super::rows::containing(rows, at);
    }
    let edge = match page {
        None => true,
        Some(p) if request.delta < 0 => p.first == 0,
        Some(p) => p.first + p.rows == p.total,
    };
    let target = super::rows::advance(rows, on, request.delta, edge)?;
    Ok((super::rows::position(&rows[target], want), want))
}

fn current_spans(
    ctx: &dyn Calls,
    window: Rd,
    over: Rd,
) -> Result<Vec<window::Span>, Error> {
    let bytes = ops::bytes(ctx, ops::lookup(ctx, window, "current")?)?;
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    let view: window::View = decode(&bytes)?;
    if view.over != over {
        return Err(Error::Stale);
    }
    Ok(view.spans)
}

pub fn values(
    mut ctx: &dyn Calls,
    rd: Rd,
) -> Result<view_options::Values, Error> {
    if rd == NONE {
        return Ok(view_options::Values::default());
    }
    let h = ctx.open(rd, Rights::READ)?;
    let result = view_options::Call(&mut ctx, h).snapshot();
    let _ = ops::close(ctx, h);
    crate::view_options::checked(result?)
}

pub fn conceal(
    ctx: &dyn Calls,
    draft: Rd,
    range: (usize, usize),
    window: Rd,
    origin: usize,
    spans: &[window::Span],
    layout: Option<&Layout>,
) -> Result<Vec<(usize, usize)>, Error> {
    use reovim_client_api::looks;
    let name = ops::info(ctx, draft)?.name.ok_or(Error::Invalid)?;
    let mut runs = Vec::new();
    for home in ops::children(ctx, reovim_client::SELF)? {
        let Ok(Some(node)) = super::serving(ctx, home, &name) else {
            continue;
        };
        let h = ctx.open(node, Rights::READ)?;
        let result = looks::Call(&mut &*ctx, h).runs(looks::Range {
            window,
            from: super::as64(range.0 + origin),
            to: super::as64(range.1 + origin),
        });
        let _ = ops::close(ctx, h);
        let Ok(answer) = result.inspect_err(|e| super::grumbled(ctx, node, *e))
        else {
            continue;
        };
        let items = match layout {
            Some(layout) => layout.present(ctx, node, None, answer).items,
            None => answer.items,
        };
        let now = if items.iter().any(|span| span.until != 0) {
            super::retained::now(ctx)?
        } else {
            0
        };
        for span in items
            .into_iter()
            .filter(|span| super::retained::alive(span.until, now))
        {
            runs.push(reovim_client_api::display::Run {
                from: span.from.saturating_sub(origin as u64),
                to: span.to.saturating_sub(origin as u64),
                style: reovim_sdk::sgr::look(span.style),
            });
        }
    }
    let mut hidden = super::rows::hidden(runs.iter());
    hidden.extend(super::rows::hidden_spans(spans, origin));
    Ok(hidden)
}

impl Layout {
    pub(super) fn present(
        &self,
        ctx: &dyn Calls,
        node: Rd,
        range: Option<&reovim_client_api::looks::Range>,
        answer: reovim_client_api::looks::Runs,
    ) -> reovim_client_api::looks::Runs {
        let (shown, full) =
            self.edits.borrow_mut().lines.present(node, range, answer);
        if full {
            super::grumbled(ctx, node, Error::NoSpace);
        }
        shown
    }
}

pub fn revision(
    ctx: &mut &dyn Calls,
    over: Rd,
    h: reovim_kernel_interface::Handle,
) -> Result<u64, Error> {
    if ops::info(*ctx, over)?.apis.contains(&history::hash()) {
        history::Call(ctx, h).current().map(|now| now.head)
    } else {
        draft::Call(ctx, h).generation()
    }
}
