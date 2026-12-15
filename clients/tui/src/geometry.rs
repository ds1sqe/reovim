//! Composition-owned cell geometry over the Client's logical tree.

mod cursor;
mod floats;
mod places;
mod tree;

#[derive(Clone)]
pub struct Edge {
    pub node: Rd,
    pub rect: geometry::Rect,
    pub axis: u8,
    pub share: u64,
    pub total: u64,
    pub minimum: u64,
    pub maximum: u64,
    pub revision: u64,
}

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};
use reovim_client::Host;
use reovim_client_api::windows::{geometry, tabs, windows};
use reovim_client_api::{NONE, window};
use reovim_kernel_interface::{
    Calls, Driver, DriverId, Error, Flags, Hash, Module, Rd, Reply, Rights,
};
use reovim_sdk::{cell, decode, ops};

pub struct Geometry {
    rd: Cell<Rd>,
    manager: Rd,
    size: Cell<(u64, u64)>,
    screen_rows: Cell<u64>,
    settled_rows: Cell<u64>,
    layouts: Rc<crate::layout::Layouts>,
    places: RefCell<Option<Rc<places::Places>>>,
    cached: RefCell<Option<Allocation>>,
}

struct Allocation {
    key: geometry::Tree,
    rectangles: Vec<geometry::Rect>,
    edges: Vec<Edge>,
}

impl Geometry {
    pub fn install(
        host: &Host,
        dev: Rd,
        layouts: Rc<crate::layout::Layouts>,
    ) -> Result<Rc<Self>, Error> {
        let ctx = host.own();
        let manager = cell::resolve(&ctx, dev, "windows")?;
        let provider = Rc::new(Self {
            rd: Cell::new(NONE),
            manager,
            size: Cell::new((80, 23)),
            screen_rows: Cell::new(24),
            settled_rows: Cell::new(23),
            layouts,
            places: RefCell::default(),
            cached: RefCell::new(None),
        });
        host.load(
            "tui-geometry",
            provider.clone(),
            alloc::vec![provider.clone()],
        )?;
        let h = ctx.open(manager, Rights::WRITE)?;
        let mut calls: &dyn Calls = &ctx;
        let result = windows::Call(&mut calls, h).geometry(provider.rd.get());
        let closed = ops::close(&ctx, h);
        if let Err(error) = result.and(closed) {
            host.unload("tui-geometry")?;
            return Err(error);
        }
        host.keeps("tui-geometry");
        Ok(provider)
    }

    pub fn size(&self, cols: u16, rows: u16, screen_rows: u16, settled: u16) {
        self.settled_rows.set(u64::from(settled.max(1)));
        if self.screen_rows.replace(u64::from(screen_rows))
            != u64::from(screen_rows)
        {
            self.cached.borrow_mut().take();
        }
        self.size.set((u64::from(cols.max(1)), u64::from(rows.max(1))));
    }

    pub fn focused(&self, ctx: &dyn Calls) -> Result<windows::Current, Error> {
        self.manager_call(ctx, current)
    }

    pub fn windows(&self, ctx: &dyn Calls) -> Result<Vec<Rd>, Error> {
        ops::children(ctx, self.manager)
    }

    pub fn current(&self, ctx: &dyn Calls) -> Result<geometry::Tree, Error> {
        let current = self.manager_call(ctx, current)?;
        let tab: tabs::Tab = decode(&ops::bytes(ctx, current.tab)?)?;
        if tab.revision != current.revision {
            return Err(Error::Stale);
        }
        let (cols, rows) = self.size.get();
        Ok(geometry::Tree {
            root: tab.root,
            revision: current.revision,
            zoom: tab.zoomed,
            size: window::Size { cols, rows },
        })
    }

    pub fn rectangles(
        &self,
        ctx: &dyn Calls,
        request: &geometry::Tree,
    ) -> Result<Vec<geometry::Rect>, Error> {
        if self.current(ctx)? != *request {
            return Err(Error::Stale);
        }
        if let Some(allocation) =
            self.cached.borrow().as_ref().filter(|a| a.key == *request)
        {
            return Ok(allocation.rectangles.clone());
        }
        let tree = self.tree(ctx, request)?;
        let places = self.places(ctx, request.revision)?;
        let size = places.files(&request.size, self.screen_rows.get());
        let mut areas = if request.zoom == NONE {
            tree.allocate(&size)?.windows
        } else {
            tree.leaf(request.zoom)?;
            alloc::vec![geometry::Rect {
                window: request.zoom,
                row: 0,
                col: 0,
                rows: size.rows,
                cols: size.cols,
            }]
        };
        let mut edges = if request.zoom == NONE {
            tree.edges(&size, request.revision)?
        } else {
            Vec::new()
        };
        for area in
            areas.iter_mut().chain(edges.iter_mut().map(|e| &mut e.rect))
        {
            area.col += places.offset(&request.size);
        }
        self.cached.replace(Some(Allocation {
            key: request.clone(),
            rectangles: areas.clone(),
            edges,
        }));
        Ok(areas)
    }

    pub fn allocation(
        &self,
        ctx: &dyn Calls,
        request: &geometry::Tree,
    ) -> Result<(Vec<geometry::Rect>, Vec<Edge>), Error> {
        let areas = self.rectangles(ctx, request)?;
        let cached = self.cached.borrow();
        let edges = cached
            .as_ref()
            .filter(|a| a.key == *request)
            .ok_or(Error::Stale)?
            .edges
            .clone();
        Ok((areas, edges))
    }

    pub fn floating_rectangles(
        &self,
        ctx: &dyn Calls,
        top: u16,
        screen: window::Size,
        mut rectangles: Vec<geometry::Rect>,
    ) -> Result<Vec<geometry::Rect>, Error> {
        let request = self.current(ctx)?;
        let count = rectangles.len();
        for area in &mut rectangles {
            area.row += u64::from(top);
        }
        let places = self.places(ctx, request.revision)?;
        rectangles.extend(places.areas(&request.size, &screen, u64::from(top)));
        floats::append(
            self,
            ctx,
            &request,
            &(u64::from(top), screen),
            &mut rectangles,
        )?;
        Ok(rectangles.split_off(count))
    }

    fn manager_call<T, F>(&self, ctx: &dyn Calls, run: F) -> Result<T, Error>
    where
        F: FnOnce(&mut windows::Call<'_, &dyn Calls>) -> Result<T, Error>,
    {
        let h = ctx.open(self.manager, Rights::READ)?;
        let mut calls = ctx;
        let result = run(&mut windows::Call(&mut calls, h));
        ops::close(ctx, h)?;
        result
    }

    fn tree(
        &self,
        ctx: &dyn Calls,
        request: &geometry::Tree,
    ) -> Result<tree::Tree, Error> {
        if self.current(ctx)? != *request {
            return Err(Error::Stale);
        }
        let mut nodes = BTreeMap::new();
        let mut order = Vec::new();
        let mut pending = alloc::vec![request.root];
        let mut seen = BTreeSet::new();
        while let Some(rd) = pending.pop() {
            load_node(self, ctx, request, rd, &mut nodes, &mut pending)?;
            unique(&mut seen, rd)?;
            order.push(rd);
        }
        tree::Tree::new(request.root, nodes, order)
    }
}

fn load_node(
    provider: &Geometry,
    ctx: &dyn Calls,
    request: &geometry::Tree,
    rd: Rd,
    nodes: &mut BTreeMap<Rd, windows::Node>,
    pending: &mut Vec<Rd>,
) -> Result<(), Error> {
    let node = provider.manager_call(ctx, |call| call.node(rd))?;
    if node.revision != request.revision {
        return Err(Error::Stale);
    }
    if !matches!(node.axis, 0..=2) {
        return Err(Error::Invalid);
    }
    if node.axis != 0 {
        pending.extend([node.second, node.first]);
    }
    nodes.insert(rd, node);
    Ok(())
}

impl Module for Geometry {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let rd = ctx.register(DriverId(0), home, Some("geometry"))?;
        ctx.report(rd, Flags::READ, &[geometry::decl()])?;
        self.rd.set(rd);
        Ok(())
    }
}

impl Driver for Geometry {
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
        geometry::dispatch(self, ctx, Rd(h), method, input).into()
    }
}

impl geometry::Api for Geometry {
    fn modal(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        tree: geometry::Tree,
    ) -> Result<Rd, Error> {
        Ok(self.places(ctx, tree.revision)?.modal(tree.size.cols))
    }

    fn bounds(&self, _: &dyn Calls, _: Rd) -> Result<window::Size, Error> {
        let (cols, rows) = self.size.get();
        Ok(window::Size { cols, rows })
    }

    fn allocate(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        request: geometry::Page,
    ) -> Result<geometry::Rects, Error> {
        let rects = self.rectangles(ctx, &request.tree)?;
        let (items, next) = page(&rects, request.after, |rect| rect.window)?;
        Ok(geometry::Rects { items: items.to_vec(), next })
    }

    fn neighbour(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        request: geometry::Neighbour,
    ) -> Result<Rd, Error> {
        let tree = self.tree(ctx, &request.tree)?;
        let places = self.places(ctx, request.tree.revision)?;
        let mut rects = tree
            .allocate(
                &places.files(&request.tree.size, self.screen_rows.get()),
            )?
            .windows;
        for area in &mut rects {
            area.col += places.offset(&request.tree.size);
        }
        let screen = window::Size {
            cols: request.tree.size.cols,
            rows: self.screen_rows.get(),
        };
        rects.extend(places.areas(&request.tree.size, &screen, 0));
        let source = rects
            .iter()
            .find(|rect| rect.window == request.window)
            .ok_or(Error::Gone)?;
        let layout = self.layouts.get(request.window);
        let point =
            cursor::project(ctx, request.window, source, layout.as_deref())?;
        neighbour(&rects, source, &request.direction, point)
    }

    fn hit(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        request: geometry::Hit,
    ) -> Result<Rd, Error> {
        let rects = self.rectangles(ctx, &request.tree)?;
        Ok(rects
            .iter()
            .find(|rect| {
                contains(rect.row, rect.rows, request.row)
                    && contains(rect.col, rect.cols, request.col)
            })
            .map_or(NONE, |rect| rect.window))
    }

    fn split(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        request: geometry::Split,
    ) -> Result<geometry::Weights, Error> {
        let size = self
            .places(ctx, request.tree.revision)?
            .files(&request.tree.size, self.screen_rows.get());
        let tree = self.tree(ctx, &request.tree)?;
        weights_page(&tree.split(&size, &request)?, request.after)
    }

    fn resize(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        request: geometry::Resize,
    ) -> Result<geometry::Weights, Error> {
        let size = self
            .places(ctx, request.tree.revision)?
            .files(&request.tree.size, self.screen_rows.get());
        let mut tree = self.tree(ctx, &request.tree)?;
        weights_page(&tree.resize(&size, &request)?, request.after)
    }

    fn fit(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        request: geometry::Fit,
    ) -> Result<geometry::Weights, Error> {
        let mut bounds = request.tree.size.clone();
        if request.axis == 0 && request.size == 0 {
            bounds.rows = self.settled_rows.get();
        }
        let size = self
            .places(ctx, request.tree.revision)?
            .files(&bounds, self.screen_rows.get());
        let tree = self.tree(ctx, &request.tree)?;
        weights_page(
            &tree.fit(&size, request.window, request.axis, request.size)?,
            request.after,
        )
    }

    fn equalize(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        request: geometry::Equalize,
    ) -> Result<geometry::Weights, Error> {
        let size = self
            .places(ctx, request.tree.revision)?
            .files(&request.tree.size, self.screen_rows.get());
        let tree = self.tree(ctx, &request.tree)?;
        let focused = self.manager_call(ctx, current)?.window;
        weights_page(&tree.equalize(&size, focused)?, request.after)
    }
}

fn weights_page(
    weights: &[geometry::Weight],
    after: Rd,
) -> Result<geometry::Weights, Error> {
    let (items, next) = page(weights, after, |weight| weight.node)?;
    Ok(geometry::Weights { items: items.to_vec(), next })
}

fn page<T>(
    items: &[T],
    after: Rd,
    identity: impl Fn(&T) -> Rd,
) -> Result<(&[T], Rd), Error> {
    let start = if after == NONE {
        0
    } else {
        items
            .iter()
            .position(|item| identity(item) == after)
            .ok_or(Error::Invalid)?
            + 1
    };
    let end = (start + 256).min(items.len());
    let next =
        if end == items.len() { NONE } else { identity(&items[end - 1]) };
    Ok((&items[start..end], next))
}

fn neighbour(
    rects: &[geometry::Rect],
    source: &geometry::Rect,
    direction: &str,
    (row, col): (u64, u64),
) -> Result<Rd, Error> {
    let axis = match direction {
        "left" | "right" => 1,
        "up" | "down" => 2,
        _ => return Err(Error::Invalid),
    };
    let point = if axis == 1 { source.row + row } else { source.col + col };
    Ok(rects
        .iter()
        .filter_map(|rect| {
            neighbour_rank(source, rect, direction, point)
                .map(|rank| (rank, rect.window))
        })
        .min_by_key(|(rank, _)| *rank)
        .map_or(source.window, |(_, rd)| rd))
}

fn neighbour_rank(
    source: &geometry::Rect,
    other: &geometry::Rect,
    direction: &str,
    point: u64,
) -> Option<(u64, u64)> {
    let (start, length, origin, span, backwards) = match direction {
        "left" => (other.col, other.cols, source.col, source.cols, true),
        "right" => (other.col, other.cols, source.col, source.cols, false),
        "up" => (other.row, other.rows, source.row, source.rows, true),
        "down" => (other.row, other.rows, source.row, source.rows, false),
        _ => return None,
    };
    let gap = if backwards {
        origin.checked_sub(start + length)?
    } else {
        start.checked_sub(origin + span)?
    };
    let horizontal = matches!(direction, "left" | "right");
    let (start, length, source_start, source_length) = if horizontal {
        (other.row, other.rows, source.row, source.rows)
    } else {
        (other.col, other.cols, source.col, source.cols)
    };
    if start >= source_start + source_length || source_start >= start + length {
        return None;
    }
    let distance = point.abs_diff(point.clamp(start, start + length - 1));
    Some((gap, distance))
}

const fn contains(start: u64, length: u64, point: u64) -> bool {
    start <= point && point - start < length
}

fn current(
    call: &mut windows::Call<'_, &dyn Calls>,
) -> Result<windows::Current, Error> {
    call.current()
}

fn unique(seen: &mut BTreeSet<Rd>, rd: Rd) -> Result<(), Error> {
    if seen.insert(rd) { Ok(()) } else { Err(Error::Invalid) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn continuation_keeps_all_branch_identities_beyond_one_page() {
        let weights: Vec<_> = (1..=300)
            .map(|node| geometry::Weight { node: Rd(node), share: 1, total: 2 })
            .collect();
        let first = weights_page(&weights, NONE).unwrap();
        assert_eq!(first.next, Rd(256));
        let second = weights_page(&weights, first.next).unwrap();
        assert_eq!(second.next, NONE);
        let gathered: Vec<_> =
            first.items.into_iter().chain(second.items).collect();
        assert_eq!(gathered, weights);
        assert_eq!(weights_page(&weights, Rd(400)), Err(Error::Invalid));
    }
}
