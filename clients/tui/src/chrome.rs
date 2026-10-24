//! Attached chrome Views, with geometry owned by the drawer.

use super::{
    BAR, CHUNK, Calls, Error, Event, Handle, Kind, NONE, Rd, Rights, String,
    Vec, decode, encode, ops, shown, window,
};

pub struct Chrome {
    root: Rd,
    bars: Vec<Bar>,
    started: bool,
}

struct Bar {
    role: String,
    root: Rd,
    view: Handle,
    size: Handle,
    told: Option<window::Size>,
    shown: window::View,
    source: Option<(Rd, Handle)>,
    text: String,
}

impl Chrome {
    pub(super) fn open(ctx: &dyn Calls, dev: Rd) -> Result<Self, Error> {
        let root = ops::lookup(ctx, dev, "regions")?;
        let _watching = ops::watch(ctx, root)?;
        Ok(Self { root, bars: Vec::new(), started: false })
    }

    pub(super) fn update(
        &mut self,
        ctx: &dyn Calls,
        events: &[Event],
    ) -> Result<bool, Error> {
        let first = !core::mem::replace(&mut self.started, true);
        let changed = events
            .iter()
            .any(|event| event.rd == self.root || event.kind == Kind::Overflow);
        let mut moved = first || changed;
        if moved {
            self.bind(ctx)?;
        }
        for bar in &mut self.bars {
            moved |= bar.read(ctx)?;
        }
        Ok(moved)
    }

    fn bind(&mut self, ctx: &dyn Calls) -> Result<(), Error> {
        let roots = ops::children(ctx, self.root)?;
        let (kept, removed): (Vec<_>, Vec<_>) =
            self.bars.drain(..).partition(|bar| roots.contains(&bar.root));
        self.bars = kept;
        for bar in removed {
            bar.close(ctx);
        }
        for root in roots {
            self.bind_one(ctx, root)?;
        }
        Ok(())
    }

    fn bind_one(&mut self, ctx: &dyn Calls, root: Rd) -> Result<(), Error> {
        if let Some(bar) = self.bars.iter_mut().find(|bar| bar.root == root) {
            bar.role = ops::info(ctx, root)?.name.ok_or(Error::Invalid)?;
            return Ok(());
        }
        self.bars.push(Bar::open(ctx, root)?);
        Ok(())
    }

    pub(super) fn top(&self, rows: u16) -> u16 {
        u16::from(rows >= 3 && self.has("bufferline"))
    }

    pub(super) const fn attached(&self) -> bool {
        !self.bars.is_empty()
    }

    pub(super) fn has(&self, role: &str) -> bool {
        self.bars.iter().any(|bar| bar.role == role)
    }

    pub(super) fn size(
        &mut self,
        ctx: &dyn Calls,
        cols: u16,
        rows: u16,
    ) -> Result<(), Error> {
        let top = self.top(rows);
        for bar in &mut self.bars {
            let visible = match bar.role.as_str() {
                "bufferline" => top > 0,
                "statusline" => rows >= 2,
                _ => false,
            };
            let size = window::Size {
                cols: u64::from(cols),
                rows: u64::from(visible),
            };
            bar.size(ctx, size)?;
        }
        Ok(())
    }

    pub(super) fn line(&self, role: &str, cols: u16) -> String {
        let text = self
            .bars
            .iter()
            .find(|bar| bar.role == role)
            .map_or("", |bar| bar.text.as_str());
        shown(text, usize::from(cols))
    }
}

impl Bar {
    fn open(ctx: &dyn Calls, root: Rd) -> Result<Self, Error> {
        let view = ctx.open(ops::lookup(ctx, root, "view")?, Rights::READ)?;
        let size = ctx.open(ops::lookup(ctx, root, "size")?, Rights::WRITE)?;
        Ok(Self {
            role: ops::info(ctx, root)?.name.ok_or(Error::Invalid)?,
            root,
            view,
            size,
            told: None,
            shown: window::View {
                over: NONE,
                top: 0,
                cursor: 0,
                shape: BAR,
                spans: Vec::new(),
                status: String::new(),
            },
            source: None,
            text: String::new(),
        })
    }

    fn read(&mut self, ctx: &dyn Calls) -> Result<bool, Error> {
        let view: window::View = decode(&ops::whole(ctx, self.view)?)?;
        self.source(ctx, view.over)?;
        let bytes = self.source.map_or_else(
            || Ok(Vec::new()),
            |(_, h)| ops::read(ctx, h, view.top, CHUNK),
        )?;
        let text = String::from_utf8_lossy(&bytes);
        let text = text.lines().next().unwrap_or("").into();
        let moved = text != self.text || view != self.shown;
        self.text = text;
        self.shown = view;
        Ok(moved)
    }

    fn size(
        &mut self,
        ctx: &dyn Calls,
        size: window::Size,
    ) -> Result<(), Error> {
        if self.told.as_ref() != Some(&size) {
            ops::write(ctx, self.size, 0, encode(&size))?;
            self.told = Some(size);
        }
        Ok(())
    }

    fn source(&mut self, ctx: &dyn Calls, over: Rd) -> Result<(), Error> {
        if self.source.as_ref().map(|(rd, _)| *rd) == Some(over) {
            return Ok(());
        }
        if let Some((_, h)) = self.source.take() {
            ops::shut(ctx, &[h]);
        }
        if over != NONE {
            self.source = Some((over, ctx.open(over, Rights::READ)?));
        }
        Ok(())
    }

    fn close(self, ctx: &dyn Calls) {
        ops::shut(ctx, &[self.view, self.size]);
        if let Some((_, h)) = self.source {
            ops::shut(ctx, &[h]);
        }
    }
}
