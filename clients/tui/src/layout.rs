//! The drawer's row provider, installed by composition once per window.

use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::Cell;
use reovim_client::Host;
use reovim_client_api::{
    NONE,
    chrome::{regions, rows, view_options},
    draft, window,
};
use reovim_kernel_interface::{
    Calls, Driver, DriverId, Error, Flags, Hash, Module, Rd, Reply, Rights,
};
use reovim_sdk::{cell, decode, ops};
use reovim_text_api::history;

pub struct Layout {
    rd: Cell<Rd>,
    pub top: Cell<usize>,
    hint: Cell<(Rd, u64)>,
}

impl Layout {
    pub fn initial(&self, view: &window::View) -> usize {
        let hint = (view.over, view.top);
        if self.hint.replace(hint) == hint {
            self.top.get()
        } else {
            super::at_of(view.top)
        }
    }

    pub fn install(host: &Host, dev: Rd) -> Result<Rc<Self>, Error> {
        let layout = Rc::new(Self {
            rd: Cell::new(NONE),
            top: Cell::new(0),
            hint: Cell::new((NONE, u64::MAX)),
        });
        host.load("tui-rows", layout.clone(), alloc::vec![layout.clone()])?;
        let ctx = host.own();
        let zero = cell::resolve(&ctx, dev, "windows/0")?;
        let h = ctx.open(zero, Rights::WRITE)?;
        let mut calls: &dyn Calls = &ctx;
        let result = window::Call(&mut calls, h).layout(layout.rd.get());
        let _ = ops::close(&ctx, h);
        if let Err(error) = result {
            let _ = host.unload("tui-rows");
            return Err(error);
        }
        host.keeps("tui-rows");
        Ok(layout)
    }
}

impl Module for Layout {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let rd = ctx.register(DriverId(0), home, Some("rows"))?;
        ctx.report(rd, Flags::READ, &[rows::decl()])?;
        self.rd.set(rd);
        Ok(())
    }
}

impl Driver for Layout {
    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        h: u64,
        _: Hash,
        method: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        rows::dispatch(self, ctx, Rd(h), method, input).into()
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
    fn moved(
        &self,
        ctx: &mut &dyn Calls,
        draft: reovim_kernel_interface::Handle,
        request: &rows::Move,
    ) -> Result<rows::Position, Error> {
        let zero = cell::resolve(*ctx, reovim_client::SELF, "dev/windows/0")?;
        let current = ops::bytes(*ctx, ops::lookup(*ctx, zero, "current")?)?;
        if !current.is_empty()
            && decode::<window::View>(&current)?.over != request.over
        {
            return Err(Error::Stale);
        }
        let size: window::Size =
            decode(&ops::bytes(*ctx, ops::lookup(*ctx, zero, "size")?)?)?;
        let context: regions::Context =
            decode(&ops::bytes(*ctx, ops::lookup(*ctx, zero, "context")?)?)?;
        let values = values(*ctx, context.options)?;
        let current = revision(ctx, request.over, draft)?;
        if current != request.head {
            return Err(Error::Stale);
        }
        let text = String::from_utf8(ops::whole(*ctx, draft)?)
            .map_err(|_| Error::Invalid)?;
        let at = super::at_of(request.at);
        if !text.is_char_boundary(at) {
            return Err(Error::Invalid);
        }
        let columns = super::at_of(size.cols).max(1);
        let gutter = super::view_options::gutter_width(
            &values,
            super::view_options::line_count(&text),
            columns,
        );
        let width = columns - gutter;
        let count = super::at_of(request.delta.unsigned_abs())
            .saturating_add(super::at_of(size.rows));
        let range = super::rows::surrounding(&text, at, count, count);
        let hidden = conceal(*ctx, request.over, range)?;
        let rows =
            super::rows::build(&text, width, &values, &hidden, at, range);
        let on = super::rows::containing(&rows, at);
        let want = request.want.first().map_or_else(
            || {
                let tab = text[at..].starts_with('\t');
                super::rows::column(&rows[on], at, tab)
            },
            |&want| super::at_of(want),
        );
        let target = super::rows::advanced(&rows, at, request.delta);
        let cursor = super::rows::position(&rows[target], want);
        let first = super::rows::top(
            &rows,
            cursor,
            self.top.get(),
            super::at_of(size.rows).max(1),
            super::at_of(values.scrolloff),
        );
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
            cursor: super::as64(cursor),
            top: super::as64(rows[first].at),
            want: request
                .want
                .first()
                .copied()
                .unwrap_or_else(|| super::as64(want)),
        })
    }
}

fn values(mut ctx: &dyn Calls, rd: Rd) -> Result<view_options::Values, Error> {
    if rd == NONE {
        return Ok(view_options::Values::default());
    }
    let h = ctx.open(rd, Rights::READ)?;
    let result = view_options::Call(&mut ctx, h).snapshot();
    let _ = ops::close(ctx, h);
    result
}

fn conceal(
    ctx: &dyn Calls,
    draft: Rd,
    range: (usize, usize),
) -> Result<Vec<(usize, usize)>, Error> {
    use reovim_client_api::looks;
    let name = ops::info(ctx, draft)?.name.ok_or(Error::Invalid)?;
    let mut runs = Vec::new();
    for home in ops::children(ctx, reovim_client::SELF)? {
        let Some(node) = super::serving(ctx, home, &name) else { continue };
        let h = ctx.open(node, Rights::READ)?;
        let result = looks::Call(&mut &*ctx, h).runs(looks::Range {
            from: super::as64(range.0),
            to: super::as64(range.1),
        });
        let _ = ops::close(ctx, h);
        for span in result?.items {
            runs.push(reovim_client_api::display::Run {
                from: span.from,
                to: span.to,
                style: reovim_sdk::sgr::look(span.style),
            });
        }
    }
    Ok(super::rows::hidden(runs.iter()))
}

fn revision(
    ctx: &mut &dyn Calls,
    over: Rd,
    h: reovim_kernel_interface::Handle,
) -> Result<u64, Error> {
    if ops::info(*ctx, over)?.apis.contains(&history::hash()) {
        history::Call(ctx, h).tree().map(|tree| tree.head)
    } else {
        draft::Call(ctx, h).generation()
    }
}
