//! One source snapshot, its query and the selected opaque identity.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write as _;
use reovim_client_api::chrome::{pick_owner, picker};
use reovim_client_api::{BAR, Key, resolver, window};
use reovim_client_sh::{Act, Line};
use reovim_kernel_interface::{Calls, Error, Flags, Handle, Kind, Rd, Rights};
use reovim_sdk::{ops, sgr};

use crate::candidates::Candidates;

pub enum Change {
    Live,
    OwnerGone,
    SourceGone,
}

pub struct Session {
    pub owner: Rd,
    pub source: Option<Rd>,
    handles: Vec<Handle>,
    cursor: u64,
    label: String,
    line: Line,
    candidates: Candidates,
    selected: usize,
    top: usize,
    pub loading: bool,
}

impl Session {
    pub fn prepare(
        ctx: &dyn Calls,
        owner: Rd,
        label: &str,
        source: Option<Rd>,
        items: impl FnOnce() -> Result<Vec<picker::Item>, Error>,
    ) -> Result<Self, Error> {
        if label.len() > 64
            || !ops::info(ctx, owner)?.apis.contains(&pick_owner::hash())
        {
            return Err(Error::Invalid);
        }
        let cursor = ops::since(ctx, 0)?.1;
        let handles = opened(ctx, owner, source)?;
        let candidates = match items().and_then(Candidates::new) {
            Ok(candidates) => candidates,
            Err(error) => {
                ops::shut(ctx, &handles);
                return Err(error);
            }
        };
        Ok(Self {
            owner,
            source,
            handles,
            cursor,
            label: plain(label),
            line: Line::default(),
            candidates,
            selected: 0,
            top: 0,
            loading: false,
        })
    }

    pub fn refresh(&mut self, ctx: &dyn Calls) -> Result<Change, Error> {
        let (events, cursor) = ops::since(ctx, self.cursor)?;
        self.cursor = cursor;
        let gone =
            |rd| events.iter().any(|e| e.rd == rd && e.kind == Kind::Gone);
        if gone(self.owner) {
            return Ok(Change::OwnerGone);
        }
        if self.source.is_some_and(gone) {
            return Ok(Change::SourceGone);
        }
        let gap = events.iter().any(|e| e.kind == Kind::Overflow);
        if gap && missing(ctx, self.owner)? {
            return Ok(Change::OwnerGone);
        }
        if gap && self.source.map_or(Ok(false), |rd| missing(ctx, rd))? {
            return Ok(Change::SourceGone);
        }
        if let Some(source) = self.source {
            self.refreshed_source(ctx, source, gap, &events)?;
        }
        Ok(Change::Live)
    }

    fn refreshed_source(
        &mut self,
        ctx: &dyn Calls,
        source: Rd,
        gap: bool,
        events: &[reovim_kernel_interface::Event],
    ) -> Result<(), Error> {
        if !gap && !events.iter().any(|e| e.rd == source) {
            return Ok(());
        }
        let selected = self.chosen();
        let mut candidates = Candidates::new(children(ctx, source)?)?;
        candidates.filter(self.line.text());
        self.selected = candidates
            .hits
            .iter()
            .position(|&i| Some(candidates.items[i].id) == selected)
            .unwrap_or(0);
        self.candidates = candidates;
        Ok(())
    }

    pub fn input(&mut self, input: &resolver::Input) -> Result<Act, Error> {
        let Some(key) = Key::of(input.press.key) else {
            return Ok(Act::Nothing);
        };
        match key {
            Key::Esc | Key::Alt(_) => return Ok(Act::Quit),
            Key::Enter | Key::Ctrl('j') => {
                return Ok(Act::Submit(String::new()));
            }
            Key::Up | Key::Ctrl('p') => {
                self.selected = self.selected.saturating_sub(1);
                return Ok(Act::Redraw);
            }
            Key::Down | Key::Ctrl('n') => {
                self.selected = (self.selected + 1)
                    .min(self.candidates.hits.len().saturating_sub(1));
                return Ok(Act::Redraw);
            }
            _ => {}
        }
        let before = self.line.clone();
        let act = self.line.key(key);
        if self.line.text().len() > 256 {
            self.line = before;
            return Err(Error::NoSpace);
        }
        if self.line.text() != before.text() {
            self.candidates.filter(self.line.text());
            self.selected = 0;
            self.top = 0;
        }
        Ok(act)
    }

    pub fn append(
        &mut self,
        items: Vec<picker::Item>,
        done: bool,
    ) -> Result<(), Error> {
        let chosen = self.chosen();
        self.candidates.append(items)?;
        self.candidates.filter(self.line.text());
        self.selected = self
            .candidates
            .hits
            .iter()
            .position(|&index| Some(self.candidates.items[index].id) == chosen)
            .unwrap_or(0);
        self.loading = !done;
        Ok(())
    }

    pub fn chosen(&self) -> Option<u64> {
        self.candidates
            .hits
            .get(self.selected)
            .map(|&index| self.candidates.items[index].id)
    }

    pub fn finish(
        self,
        mut ctx: &dyn Calls,
        choice: Option<u64>,
        notify: bool,
    ) -> Result<(), Error> {
        let result = if !notify {
            Ok(())
        } else if let Some(id) = choice {
            pick_owner::Call(&mut ctx, self.handles[0]).choose(id)
        } else {
            pick_owner::Call(&mut ctx, self.handles[0]).cancel()
        };
        ops::shut(ctx, &self.handles);
        result
    }

    pub fn render(
        &mut self,
        over: Rd,
        size: &window::Size,
    ) -> (String, window::View) {
        let (mut text, column) = self.line.render(&self.label);
        let cursor = text
            .char_indices()
            .nth(usize::from(column))
            .map_or(text.len(), |(at, _)| at);
        let top = query_start(&text, cursor, size.cols.max(1));
        if self.loading {
            let _ = write!(text, "  [loading {}]", self.candidates.items.len());
        }
        let room = usize::try_from(size.rows.saturating_sub(1).clamp(1, 8))
            .unwrap_or(8);
        self.top = self.top.min(self.selected);
        if self.selected >= self.top + room {
            self.top = self.selected + 1 - room;
        }
        let spans = self.rows(&mut text);
        (
            text,
            window::View {
                over,
                top: top as u64,
                cursor: cursor as u64,
                shape: BAR,
                spans,
                status: String::new(),
            },
        )
    }

    fn rows(&self, text: &mut String) -> Vec<window::Span> {
        let mut spans = Vec::new();
        for (row, &index) in
            self.candidates.hits.iter().enumerate().skip(self.top).take(8)
        {
            spans.extend(self.row(text, row, index));
        }
        let empty =
            if self.loading { "\n  Loading..." } else { "\n  No matches" };
        if self.candidates.hits.is_empty() {
            text.push_str(empty);
        }
        spans
    }
    fn row(
        &self,
        text: &mut String,
        row: usize,
        index: usize,
    ) -> Option<window::Span> {
        text.push('\n');
        let start = text.len();
        let selected = row == self.selected;
        text.push_str(if selected { "> " } else { "  " });
        let item = &self.candidates.items[index];
        text.push_str(&plain(&item.text));
        if !item.doc.is_empty() {
            text.push_str("  ");
            text.push_str(&plain(item.doc.lines().next().unwrap_or("")));
        }
        selected.then_some(window::Span {
            from: start as u64,
            to: text.len() as u64,
            style: sgr::PICKER_SELECTION,
        })
    }
}

fn opened(
    ctx: &dyn Calls,
    owner: Rd,
    source: Option<Rd>,
) -> Result<Vec<Handle>, Error> {
    let mut handles = alloc::vec![ctx.open(owner, Rights::WRITE)?];
    let result = (|| {
        handles.push(ops::watch(ctx, owner)?);
        if let Some(source) = source {
            handles.push(ops::watch(ctx, source)?);
        }
        Ok(())
    })();
    if let Err(error) = result {
        ops::shut(ctx, &handles);
        return Err(error);
    }
    Ok(handles)
}

pub fn children(
    ctx: &dyn Calls,
    source: Rd,
) -> Result<Vec<picker::Item>, Error> {
    if !ops::info(ctx, source)?.flags.contains(Flags::CONTAINER) {
        return Err(Error::Invalid);
    }
    let children = ops::children(ctx, source)?;
    if children.len() > 16384 {
        return Err(Error::NoSpace);
    }
    children
        .into_iter()
        .map(|rd| {
            let info = ops::info(ctx, rd)?;
            Ok(picker::Item {
                id: rd.0,
                text: info.name.unwrap_or_else(|| format!("rd:{}", rd.0)),
                doc: String::new(),
            })
        })
        .collect()
}

fn missing(ctx: &dyn Calls, rd: Rd) -> Result<bool, Error> {
    match ops::info(ctx, rd) {
        Ok(_) => Ok(false),
        Err(Error::Gone | Error::Closed | Error::Invalid) => Ok(true),
        Err(error) => Err(error),
    }
}

fn query_start(text: &str, cursor: usize, cols: u64) -> usize {
    let room = usize::try_from(cols.saturating_sub(1)).unwrap_or(usize::MAX);
    let mut width = 0;
    let mut start = cursor;
    for (at, c) in text[..cursor].char_indices().rev() {
        width += reovim_client_api::width(c);
        if width > room {
            break;
        }
        start = at;
    }
    start
}

fn plain(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if c.is_control() {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    out
}
