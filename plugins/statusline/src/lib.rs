#![no_std]
#![forbid(unsafe_code)]
//! The statusline: presentation over the editing window's cells.
//!
//! ```
//! let _plugin = reovim_plugin_statusline::boot();
//! ```

extern crate alloc;

use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cell::{OnceCell, RefCell};
use core::fmt::Write as _;

use reovim_client_api::chrome::regions::Context;
use reovim_client_api::{BLOCK, NONE, draft, open, width, window};
use reovim_client_region::{Region, Surface, bufferlist, drafted};
use reovim_kernel_interface::{
    Booted, Calls, Driver, Error, Flags, Handle, Module, Rd, Reply, Rights,
};
use reovim_sdk::walk::ROOT;
use reovim_sdk::{cell, decode, encode, ops, progress};
use reovim_text_api::{history, pages, text};

/// A statusline Plugin over the Client's declared chrome region.
///
/// ```
/// let _plugin = reovim_plugin_statusline::boot();
/// ```
#[must_use]
pub fn boot() -> Booted {
    let plugin = Rc::new(Statusline::default());
    Booted { module: plugin.clone(), drivers: alloc::vec![plugin] }
}

#[derive(Default)]
struct Statusline {
    surface: Surface,
    buffer: OnceCell<(Rd, Handle)>,
    cells: OnceCell<Cells>,
    text: RefCell<String>,
    parts: RefCell<Option<Parts>>,
}

struct Parts {
    /// The file's name, where the cursor is, and the revision.
    summary: String,
    word: String,
    /// The editor waits for a key and says for which in `word`.
    waits: bool,
}

struct Cells {
    manager: Rd,
}

impl Module for Statusline {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        self.surface.attach(ctx, home, "statusline", &[])?;
        let buffer = drafted(ctx, None)?;
        ops::put(ctx, ops::lookup(ctx, buffer, "owner")?, encode(&home))?;
        let h = ctx.open(buffer, Rights::READ.union(Rights::WRITE))?;
        self.buffer.set((buffer, h)).map_err(|_| Error::Busy)?;
        let at = |name| cell::resolve(ctx, ROOT, name);
        let cells = Cells { manager: at("/self/dev/windows")? };
        self.surface.watch(ctx, cells.manager)?;
        self.cells.set(cells).map_err(|_| Error::Busy)
    }
}

impl Driver for Statusline {
    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }

    fn read(
        &self,
        ctx: &dyn Calls,
        _: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        self.surface.read(at, len, || self.framed(ctx))
    }
}

impl Statusline {
    fn framed(&self, mut ctx: &dyn Calls) -> Result<Vec<u8>, Error> {
        let _cells = self.cells.get().ok_or(Error::Closed)?;
        let window = Region::focused(ctx)?;
        let current = cell::resolve(ctx, window, "current")?;
        let ask = cell::resolve(ctx, window, "ask")?;
        let context = cell::resolve(ctx, window, "context")?;
        for rd in [current, ask, context] {
            self.surface.watch(ctx, rd)?;
        }
        let bytes = ops::bytes(ctx, current)?;
        let word = self.words(ctx, window, &bytes, ask, context)?;
        let &(buffer, h) = self.buffer.get().ok_or(Error::Closed)?;
        if *self.text.borrow() != word {
            let edit = text::Edit {
                at: 0,
                len: self.text.borrow().len() as u64,
                text: word.clone(),
            };
            text::Call(&mut ctx, h).replace(edit)?;
            *self.text.borrow_mut() = word;
        }
        Ok(encode(&window::View {
            over: buffer,
            top: 0,
            cursor: 0,
            shape: BLOCK,
            spans: Vec::new(),
            status: String::new(),
        }))
    }
    fn words(
        &self,
        ctx: &dyn Calls,
        window: Rd,
        bytes: &[u8],
        ask: Rd,
        context: Rd,
    ) -> Result<String, Error> {
        if bytes.is_empty() {
            return Ok(String::new());
        }
        let view: window::View = decode(bytes)?;
        if self.surface.changed(ctx)? {
            let ask: open::Ask = decode(&ops::bytes(ctx, ask)?)?;
            let context: Context = decode(&ops::bytes(ctx, context)?)?;
            self.parts.replace(Some(row(
                ctx,
                &self.surface,
                &view,
                &ask,
                &context,
            )?));
        }
        let parts = self.parts.borrow();
        let parts = parts.as_ref().ok_or(Error::Busy)?;
        let mut line = parts.summary.clone();
        append(&mut line, &ruler(ctx, window, view.over)?);
        line.push_str("   ");
        if parts.waits {
            let cols = self.surface.region()?.size(ctx)?.cols;
            let cols = usize::try_from(cols).unwrap_or(usize::MAX);
            let word = parts.word.chars().map(width).sum();
            line = tail(line, cols.saturating_sub(word));
        }
        Ok(line + &parts.word)
    }
}

/// The end of `line` in `room` cells. The file name in front gives way.
fn tail(line: String, room: usize) -> String {
    if line.chars().map(width).sum::<usize>() <= room {
        return line;
    }
    let mut used = usize::from(room != 0);
    let cut = line.char_indices().rev().find(|(_, c)| {
        used += width(*c);
        used > room
    });
    let from = cut.map_or(0, |(at, c)| at + c.len_utf8());
    let mark = if room == 0 { "" } else { "…" };
    format!("{mark}{}", &line[from..])
}

fn ruler(mut ctx: &dyn Calls, window: Rd, over: Rd) -> Result<String, Error> {
    let rd = ops::lookup(ctx, window, "layout")?;
    let h = ctx.open(rd, Rights::READ)?;
    let result =
        reovim_client_api::windows::pointer_rows::Call(&mut ctx, h).painted();
    ops::close(ctx, h)?;
    match result {
        Ok(m) if m.stamp.over == over => Ok(relative(&m)),
        Ok(_) | Err(Error::Busy | Error::Unsupported) => Ok(String::new()),
        Err(error) => Err(error),
    }
}

fn relative(
    metrics: &reovim_client_api::windows::pointer_rows::Metrics,
) -> String {
    let below = metrics
        .total
        .saturating_sub(metrics.top)
        .saturating_sub(metrics.visible);
    match (metrics.top, below) {
        (0, 0) => "All".into(),
        (0, _) => "Top".into(),
        (_, 0) => "Bot".into(),
        (above, below) => alloc::format!(
            "{}%",
            u128::from(above) * 100 / (u128::from(above) + u128::from(below))
        ),
    }
}

fn row(
    mut ctx: &dyn Calls,
    surface: &Surface,
    view: &window::View,
    ask: &open::Ask,
    context: &Context,
) -> Result<Parts, Error> {
    for rd in [context.mode, context.pending, context.recording, context.search]
    {
        if rd != NONE {
            surface.watch(ctx, rd)?;
        }
    }
    if view.over != NONE {
        surface.watch(ctx, view.over)?;
    }
    let name = name(ctx, view.over, ask)?;
    // A line end in a name would hide what stands behind it.
    let name = reovim_client_api::one_line(&name);
    let apis = if view.over == NONE {
        Vec::new()
    } else {
        ops::info(ctx, view.over)?.apis
    };
    let versioned = apis.contains(&history::hash());
    let (line, col, head, published, flush) = if view.over == NONE {
        (1, 1, 0, 0, String::new())
    } else {
        let h = ctx.open(view.over, Rights::READ)?;
        let position = position(ctx, view.over, h, view.cursor);
        let current = if versioned {
            history::Call(&mut ctx, h).current().map(Some)
        } else {
            Ok(None)
        };
        let flush = flushing(ctx, h, apis.contains(&draft::hash()));
        ops::close(ctx, h)?;
        let (line, col) = position?;
        let (head, published) =
            current?.map_or((0, 0), |now| (now.head, now.published));
        (line, col, head, published, flush?)
    };
    let mark = if head == published { "" } else { "[+]" };
    let mut word = view.status.clone();
    let mode = fact(ctx, context.mode)?;
    if word.is_empty() && !matches!(mode.as_str(), "" | "normal" | "command") {
        word = format!("-- {} --", mode.to_uppercase());
    }
    let pending = pending_word(&fact(ctx, context.pending)?);
    append(&mut word, &pending);
    let recording = fact(ctx, context.recording)?;
    if !recording.is_empty() {
        append(
            &mut word,
            &format!("recording @{}", recording.to_ascii_lowercase()),
        );
    }
    if mode != "command" {
        append(&mut word, &progress_word(ctx, surface, context.search)?);
    }
    let mut revision = if versioned {
        format!("r{head}{mark}")
    } else if view.over != NONE {
        String::from("[readonly]")
    } else {
        String::new()
    };
    append(&mut revision, &flush);
    let summary = format!("{name}  {line}:{col}  {revision}");
    Ok(Parts { summary, word, waits: !pending.is_empty() })
}

fn flushing(
    mut ctx: &dyn Calls,
    h: Handle,
    draft: bool,
) -> Result<String, Error> {
    if !draft {
        return Ok(String::new());
    }
    let status = draft::Call(&mut ctx, h).status()?;
    Ok(flush_word(&status))
}

fn flush_word(status: &draft::Status) -> String {
    let mut word = if status.uncertain {
        String::from("[?]")
    } else if status.pending {
        String::from("[~]")
    } else {
        String::new()
    };
    append(&mut word, &status.error);
    word
}

#[cfg(test)]
#[path = "flush_tests.rs"]
mod flush_tests;

fn append(word: &mut String, extra: &str) {
    if extra.is_empty() {
        return;
    }
    if !word.is_empty() {
        word.push(' ');
    }
    word.push_str(extra);
}

/// Both lines of the pending cell; either can be empty.
fn pending_word(fact: &str) -> String {
    let lines: Vec<_> = fact.lines().filter(|line| !line.is_empty()).collect();
    lines.join("; ")
}

fn fact(ctx: &dyn Calls, rd: Rd) -> Result<String, Error> {
    if rd == NONE {
        return Ok(String::new());
    }
    let bytes = ops::bytes(ctx, rd)?;
    let text = core::str::from_utf8(&bytes).map_err(|_| Error::Invalid)?;
    Ok(text.trim_end_matches('\n').to_string())
}

fn name(ctx: &dyn Calls, draft: Rd, ask: &open::Ask) -> Result<String, Error> {
    if draft != NONE && ops::info(ctx, draft)?.flags.contains(Flags::CONTAINER)
    {
        match ops::lookup(ctx, draft, "source") {
            Ok(rd) => {
                let source = decode(&ops::bytes(ctx, rd)?)?;
                return bufferlist::source_name(ctx, source, &ask.name);
            }
            Err(Error::Invalid) => {}
            Err(error) => return Err(error),
        }
    }
    if ask.target != NONE
        && !ops::info(ctx, ask.target)?
            .apis
            .contains(&reovim_client_api::draft::hash())
    {
        return Ok(ops::info(ctx, ask.target)?.name.unwrap_or_default());
    }
    Ok(ask
        .name
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("[No Name]")
        .into())
}

fn position(
    ctx: &dyn Calls,
    over: Rd,
    h: Handle,
    cursor: u64,
) -> Result<(u64, u64), Error> {
    if ops::info(ctx, over)?.apis.contains(&pages::hash()) {
        return paged_position(ctx, h, cursor);
    }
    let (mut at, mut line, mut col) = (0, 1, 1);
    while at < cursor {
        let len = u32::try_from((cursor - at).min(64 * 1024))
            .map_err(|_| Error::Invalid)?;
        let bytes = ops::read(ctx, h, at, len)?;
        if bytes.is_empty() {
            break;
        }
        (line, col) = counted(&bytes, line, col);
        at += bytes.len() as u64;
    }
    Ok((line, col))
}

fn paged_position(
    mut ctx: &dyn Calls,
    h: Handle,
    cursor: u64,
) -> Result<(u64, u64), Error> {
    let shape = pages::Call(&mut ctx, h).snapshot()?;
    if shape.generation == 0
        || shape.stride == 0
        || shape.rows.checked_mul(u64::from(shape.stride)) != Some(shape.length)
        || cursor > shape.length
    {
        return Err(Error::Invalid);
    }
    let stride = u64::from(shape.stride);
    let line = cursor / stride;
    if cursor == shape.length {
        return Ok((line + 1, 1));
    }
    let window = pages::Call(&mut ctx, h).read(pages::Page {
        expected: shape.generation,
        first: line,
        count: 1,
    })?;
    if window.generation != shape.generation
        || window.first != line
        || window.text.len() as u64 != stride
        || pages::Call(&mut ctx, h).snapshot()? != shape
    {
        return Err(Error::Stale);
    }
    let prefix = window
        .text
        .get(..usize::try_from(cursor % stride).map_err(|_| Error::NoSpace)?)
        .ok_or(Error::Invalid)?;
    Ok((line + 1, prefix.chars().count() as u64 + 1))
}

fn progress_word(
    ctx: &dyn Calls,
    surface: &Surface,
    source: Rd,
) -> Result<String, Error> {
    if source == NONE {
        return Ok(String::new());
    }
    let view: Rd = decode(&ops::bytes(ctx, source)?)?;
    if view == NONE {
        return Ok(String::new());
    }
    let rd = ops::lookup(ctx, view, "progress")?;
    surface.watch(ctx, rd)?;
    let info = ops::info(ctx, rd)?;
    if !info.apis.contains(&progress::hash()) {
        return Err(Error::Invalid);
    }
    let value = progress::read(ctx, rd)?;
    let parent = ops::parent(ctx, view)?;
    let verb = ops::info(ctx, parent)?.name.ok_or(Error::Invalid)?;
    Ok(progress_text(&verb, &info, &value))
}

fn progress_text(
    verb: &str,
    info: &reovim_kernel_interface::Info,
    value: &progress::Progress,
) -> String {
    if value.total != 0 && value.done >= value.total {
        return String::new();
    }
    let mut word = format!("{}ING ", verb.to_uppercase());
    if value.total == 0 {
        word.push_str(&value.done.to_string());
    } else {
        let scaled = u128::from(value.done) * 100_000 / u128::from(value.total);
        let _ = write!(word, "{}.{:03}%", scaled / 1000, scaled % 1000);
    }
    if let Some(eta) = progress::eta(info, value) {
        let _ = write!(word, " ~{}s", eta.div_ceil(1_000_000_000));
    }
    word
}

fn counted(bytes: &[u8], mut line: u64, mut col: u64) -> (u64, u64) {
    for byte in bytes {
        if *byte == b'\n' {
            line += 1;
            col = 1;
        } else if byte & 0xc0 != 0x80 {
            col += 1;
        }
    }
    (line, col)
}

#[cfg(test)]
mod tests;
