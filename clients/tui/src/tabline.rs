//! Cached default tab labels over public Client resources.

use alloc::collections::{BTreeMap, btree_map::Entry};
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write as _;
use reovim_client_api::windows::{tabs, windows};
use reovim_client_api::{NONE, display, open};
use reovim_client_region::bufferlist;
use reovim_kernel_interface::{Calls, Error, Event, Handle, Kind, Rd, Rights};
use reovim_sdk::{cell, decode, ops, sgr};

pub struct Tabline {
    manager: Rd,
    tabs: Rd,
    option: Rd,
    watches: BTreeMap<Rd, Handle>,
    labels: Vec<Label>,
    policy: u8,
    started: bool,
    custom: bool,
}

struct Label {
    prefix: String,
    name: String,
    active: bool,
}

impl Tabline {
    pub fn open(ctx: &dyn Calls, dev: Rd) -> Result<Self, Error> {
        Ok(Self {
            manager: cell::resolve(ctx, dev, "windows")?,
            tabs: cell::resolve(ctx, dev, "tabs")?,
            option: cell::resolve(ctx, dev, "display/0/options/showtabline")?,
            watches: BTreeMap::new(),
            labels: Vec::new(),
            policy: 1,
            started: false,
            custom: false,
        })
    }

    pub fn update(
        &mut self,
        ctx: &dyn Calls,
        events: &[Event],
        custom: bool,
    ) -> Result<bool, Error> {
        let changed = !self.started
            || self.custom != custom
            || events.iter().any(|event| {
                self.watches.contains_key(&event.rd)
                    || event.kind == Kind::Overflow
            });
        if !changed {
            return Ok(false);
        }
        let mut dependencies =
            alloc::vec![self.manager, self.tabs, self.option];
        let value = ops::bytes(ctx, self.option)?;
        self.policy = core::str::from_utf8(&value)
            .map_err(|_| Error::Invalid)?
            .trim()
            .parse()
            .map_err(|_| Error::Invalid)?;
        self.custom = custom;
        let order = ops::children(ctx, self.tabs)?;
        let h = ctx.open(self.manager, Rights::READ)?;
        let mut caller = ctx;
        let labels = if !custom
            && (self.policy == 2 || (self.policy == 1 && order.len() > 1))
        {
            labels(
                ctx,
                &mut windows::Call(&mut caller, h),
                &order,
                self.manager,
                &mut dependencies,
            )
        } else {
            Ok(Vec::new())
        };
        ops::close(ctx, h)?;
        self.labels = labels?;
        reconcile(ctx, &mut self.watches, &dependencies)?;
        self.started = true;
        Ok(true)
    }

    pub const fn enabled(&self) -> bool {
        self.policy != 0
    }

    pub const fn visible(&self) -> bool {
        self.policy == 2 || (self.policy == 1 && self.labels.len() > 1)
    }

    pub fn drawn(&self, cols: u16, theme: &sgr::Theme) -> display::Line {
        let mut text = String::new();
        let mut runs = Vec::new();
        let maximum =
            usize::from(cols).div_ceil(self.labels.len().max(1)).max(6);
        for label in &self.labels {
            append_label(&mut text, &mut runs, label, maximum);
        }
        let close = self.labels.len() > 1 && cols != 0;
        let available = cols.saturating_sub(u16::from(close));
        let mut text = super::shown(&text, usize::from(available));
        let width =
            text.chars().fold(0, |cell, c| super::next_cell(cell, c, 8));
        text.push_str(
            &" ".repeat(usize::from(available).saturating_sub(width)),
        );
        if close {
            text.push('X');
        }
        let base = super::theme::region(theme, "bufferline");
        let runs: Vec<_> = runs
            .into_iter()
            .map(|run: display::Run| display::Run {
                style: theme.look(run.style),
                ..run
            })
            .collect();
        super::chrome::painted_line(&text, &runs, base, cols)
    }
}

fn labels(
    ctx: &dyn Calls,
    call: &mut windows::Call<'_, &dyn Calls>,
    tabs: &[Rd],
    manager: Rd,
    dependencies: &mut Vec<Rd>,
) -> Result<Vec<Label>, Error> {
    let active = call.current()?.tab;
    let mut counts = BTreeMap::<Rd, usize>::new();
    for window in ops::children(ctx, manager)? {
        let window = call.inspect(window)?;
        *counts.entry(window.tab).or_default() += usize::from(!window.floating);
    }
    let mut labels = Vec::new();
    for tab in tabs {
        let count = counts.get(tab).copied().unwrap_or(1);
        labels.push(label(ctx, call, *tab, count, active, dependencies)?);
    }
    Ok(labels)
}

fn label(
    ctx: &dyn Calls,
    call: &mut windows::Call<'_, &dyn Calls>,
    tab: Rd,
    count: usize,
    active: Rd,
    dependencies: &mut Vec<Rd>,
) -> Result<Label, Error> {
    dependencies.push(tab);
    let state: tabs::Tab = decode(&ops::bytes(ctx, tab)?)?;
    let binding = call.inspect(state.focused)?;
    let ask = ops::lookup(ctx, state.focused, "ask")?;
    dependencies.extend([ask, ops::lookup(ctx, state.focused, "current")?]);
    let ask: open::Ask = decode(&ops::bytes(ctx, ask)?)?;
    let (name, modified) = buffer_label(ctx, binding.over, &ask, dependencies)?;
    let mut prefix = String::from(" ");
    if count > 1 {
        let _ = write!(prefix, "{count}");
    }
    if modified {
        prefix.push('+');
    }
    if count > 1 || modified {
        prefix.push(' ');
    }
    Ok(Label { prefix, name, active: tab == active })
}

fn buffer_label(
    ctx: &dyn Calls,
    buffer: Rd,
    ask: &open::Ask,
    dependencies: &mut Vec<Rd>,
) -> Result<(String, bool), Error> {
    if buffer == NONE {
        return Ok(("[No Name]".into(), false));
    }
    dependencies.push(buffer);
    let name = bufferlist::entry(ctx, buffer, buffer, ask)?.map_or_else(
        || {
            if ask.name.is_empty() {
                "[No Name]".into()
            } else {
                ask.name.clone()
            }
        },
        |entry| entry.name,
    );
    Ok((name, bufferlist::modified(ctx, buffer)?))
}

fn append_label(
    text: &mut String,
    runs: &mut Vec<display::Run>,
    label: &Label,
    maximum: usize,
) {
    let start = text.len() as u64;
    text.push_str(&label.prefix);
    let room = maximum.saturating_sub(label.prefix.len() + 1);
    let name = reovim_client_api::one_line(&label.name);
    text.push_str(suffix(&name, room));
    text.push(' ');
    if label.active {
        runs.push(display::Run {
            from: start,
            to: text.len() as u64,
            style: sgr::BUFFERLINE_CURRENT,
        });
    }
}

fn suffix(name: &str, room: usize) -> &str {
    let mut from = name.len();
    let mut cells = 0;
    for (byte, c) in name.char_indices().rev() {
        let width = super::width(c);
        if cells + width > room {
            break;
        }
        cells += width;
        from = byte;
    }
    &name[from..]
}

fn reconcile(
    ctx: &dyn Calls,
    watches: &mut BTreeMap<Rd, Handle>,
    dependencies: &[Rd],
) -> Result<(), Error> {
    for (rd, h) in core::mem::take(watches) {
        if dependencies.contains(&rd) {
            watches.insert(rd, h);
        } else {
            ops::close(ctx, h)?;
        }
    }
    for rd in dependencies {
        if let Entry::Vacant(entry) = watches.entry(*rd) {
            entry.insert(ops::watch(ctx, *rd)?);
        }
    }
    Ok(())
}
