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
    /// The query and the choice before the last paste. One that is refused
    /// leaves the query so again, and then the choice.
    pasted: Option<(String, Option<u64>)>,
    /// The choice to take when a live search finds it again. Until then
    /// nothing is chosen.
    again: Option<u64>,
    top: usize,
    pub loading: bool,
    pub epoch: u64,
    pub live: bool,
    valid: bool,
    status: String,
    preview: String,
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
            pasted: None,
            again: None,
            top: 0,
            loading: false,
            epoch: 0,
            live: false,
            valid: true,
            status: String::new(),
            preview: String::new(),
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
        self.candidates = candidates;
        self.choose(selected);
        Ok(())
    }

    /// The row of `id`, or the first where there is none. Whether it is
    /// there.
    fn choose(&mut self, id: Option<u64>) -> bool {
        let items = &self.candidates.items;
        let mut hits = self.candidates.hits.iter();
        let row = hits.position(|&index| Some(items[index].id) == id);
        self.selected = row.unwrap_or(0);
        row.is_some()
    }

    pub fn input(&mut self, input: &resolver::Input) -> Result<Act, Error> {
        let Some(key) = Key::of(input.press.key) else {
            return Ok(Act::Nothing);
        };
        if matches!(key, Key::Up | Key::Down | Key::Ctrl('p' | 'n')) {
            self.again = None;
        }
        match key {
            Key::Paste(_) => {
                let chosen = self.again.or_else(|| self.chosen());
                self.pasted = Some((self.line.text().into(), chosen));
            }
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
            self.filter();
            self.top = 0;
            self.chosen_before_paste();
        }
        Ok(act)
    }

    /// The query has changed: the first row, or what was chosen where the
    /// query is as it was before a paste.
    fn chosen_before_paste(&mut self) {
        let same = |(text, _): &&(String, _)| text == self.line.text();
        let id = self.pasted.as_ref().filter(same).and_then(|(_, id)| *id);
        self.again = id.filter(|_| self.live);
        self.choose(id);
    }

    pub fn append(
        &mut self,
        items: Vec<picker::Item>,
        done: bool,
        status: String,
    ) -> Result<(), Error> {
        if self.live && !self.valid {
            return Err(Error::Invalid);
        }
        let chosen = self.again.or_else(|| self.chosen());
        let first = self.candidates.items.len();
        self.candidates.append(items)?;
        if self.live {
            self.candidates.hits.extend(first..self.candidates.items.len());
        } else {
            self.filter();
        }
        if self.choose(chosen) || done {
            self.again = None;
        }
        self.loading = !done;
        self.status = status;
        Ok(())
    }

    fn filter(&mut self) {
        if !self.live {
            self.candidates.filter(self.line.text());
        }
    }

    pub fn text(&self) -> &str {
        self.line.text()
    }

    pub fn handle(&self) -> Handle {
        self.handles[0]
    }

    pub fn query(&mut self, epoch: u64) -> pick_owner::Query {
        self.epoch = epoch;
        self.valid = false;
        self.loading = true;
        self.preview.clear();
        self.status = "Searching...".into();
        if self.line.text().is_empty() {
            self.candidates.clear();
            self.loading = false;
            self.status.clear();
        }
        pick_owner::Query { epoch, text: self.line.text().into() }
    }

    pub fn replace(&mut self, args: picker::Replacement) -> Result<(), Error> {
        if !self.live {
            return Err(Error::Unsupported);
        }
        if args.valid {
            self.candidates = Candidates::new(args.items)?;
            self.top = 0;
            let ended = self.choose(self.again) || args.done;
            self.again = self.again.filter(|_| !ended);
        } else if !args.items.is_empty() {
            return Err(Error::Invalid);
        }
        self.valid = args.valid;
        self.loading = !args.done;
        self.status = args.status;
        self.preview.clear();
        Ok(())
    }

    pub fn preview(&mut self, id: u64, text: String) -> bool {
        if !self.live || self.chosen() != Some(id) || self.preview == text {
            return false;
        }
        self.preview = text;
        true
    }

    pub fn preview_choice(&self) -> Option<pick_owner::Choice> {
        if !self.live {
            return None;
        }
        self.chosen().map(|id| pick_owner::Choice { epoch: self.epoch, id })
    }

    pub fn chosen(&self) -> Option<u64> {
        if !self.valid || self.again.is_some() {
            return None;
        }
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
            pick_owner::Call(&mut ctx, self.handles[0])
                .choose(pick_owner::Choice { epoch: self.epoch, id })
        } else {
            pick_owner::Call(&mut ctx, self.handles[0]).cancel(self.epoch)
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
        let cursor =
            text.char_indices().nth(column).map_or(text.len(), |(at, _)| at);
        let top = query_start(&text, cursor, size.cols.max(1));
        if !self.status.is_empty() {
            let _ = write!(text, "  [{}]", plain(&self.status));
        } else if self.loading {
            let _ = write!(text, "  [loading {}]", self.candidates.items.len());
        }
        let available = size.rows.saturating_sub(1).min(8) as usize;
        let preview = usize::from(!self.preview.is_empty()) * 3;
        let room = available.saturating_sub(preview).max(1);
        self.top = self.top.min(self.selected);
        if self.selected >= self.top + room {
            self.top = self.selected + 1 - room;
        }
        let spans = self.rows(&mut text, 8 - preview);
        for line in self.preview.lines().take(preview) {
            text.push_str("\n  ");
            text.push_str(&plain(line));
        }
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

    fn rows(&self, text: &mut String, room: usize) -> Vec<window::Span> {
        let mut spans = Vec::new();
        for (row, &index) in
            self.candidates.hits.iter().enumerate().skip(self.top).take(room)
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
        let selected =
            self.valid && self.again.is_none() && row == self.selected;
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
