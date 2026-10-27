//! Pull one bounded Search step or one cached line fragment per read.

mod line;
mod stream;
pub use stream::Streams;

use alloc::collections::VecDeque;
use alloc::format;
use alloc::vec::Vec;
use line::Line;
use reovim_kernel_interface::{Calls, Error, Handle, Rd, Rights};
use reovim_sdk::{
    cell,
    command_stream::{CHUNK, Read, Status, Stream},
    ops,
    walk::ROOT,
};
use reovim_search_api::{ENTRY, directory, entries, search};

pub struct Directory {
    root: Rd,
    held: Option<Handle>,
    matches: Handle,
    pub progress: Rd,
    at: u64,
    out_at: u64,
    first: u64,
    queue: VecDeque<(search::Match, Result<u64, Error>)>,
    outcomes: VecDeque<directory::Outcome>,
    line: Option<Line>,
    emit: Option<Emit>,
    output: [VecDeque<u8>; 2],
    eof: bool,
    errors_done: bool,
    code: u8,
    files: bool,
    last: Option<Rd>,
    skipped: Option<Rd>,
    pub status: Status,
}

struct Emit {
    header: Vec<u8>,
    head: usize,
    text: usize,
}

impl Directory {
    pub fn new(
        mut ctx: &dyn Calls,
        root: Rd,
        pattern: &str,
        files: bool,
    ) -> Result<Self, Error> {
        let open = cell::resolve(ctx, ROOT, "/module/search/open")?;
        let h = ctx.open(open, Rights::WRITE)?;
        let result = search::Call(&mut ctx, h).open(search::Open {
            source: root,
            pattern: pattern.into(),
            from: 0,
            ignorecase: true,
            smartcase: true,
        });
        ops::close(ctx, h)?;
        let view = result?;
        let held = ctx.open(view, Rights::READ)?;
        let result = Self::holding(ctx, root, view, held, files);
        result.inspect_err(|_| {
            let _ = ops::close(ctx, held);
        })
    }

    fn holding(
        ctx: &dyn Calls,
        root: Rd,
        view: Rd,
        held: Handle,
        files: bool,
    ) -> Result<Self, Error> {
        let progress = cell::resolve(ctx, view, "progress")?;
        let matches =
            ctx.open(cell::resolve(ctx, view, "matches")?, Rights::READ)?;
        Ok(Self {
            root,
            held: Some(held),
            matches,
            progress,
            at: 0,
            out_at: 0,
            first: 0,
            queue: VecDeque::new(),
            outcomes: VecDeque::new(),
            line: None,
            emit: None,
            output: [VecDeque::new(), VecDeque::new()],
            eof: false,
            errors_done: false,
            code: 1,
            files,
            last: None,
            skipped: None,
            status: Status::Running,
        })
    }

    pub fn read(
        &mut self,
        ctx: &dyn Calls,
        stream: Stream,
        len: u32,
        position: Option<u64>,
    ) -> Result<Read, Error> {
        if position.is_some_and(|at| at != self.out_at) {
            return Err(Error::Stale);
        }
        let index = usize::from(stream == Stream::Err);
        if self.output[index].is_empty()
            && self.status == Status::Running
            && let Err(error) = self.step(ctx)
        {
            self.refused(error);
        }
        let size = self.output[index].len().min(len as usize);
        if index == 0 {
            self.out_at += size as u64;
        }
        if size != 0 {
            return Ok(Read::Data(self.output[index].drain(..size).collect()));
        }
        Ok(if self.status == Status::Running {
            Read::Pending
        } else {
            Read::Eof
        })
    }

    fn step(&mut self, ctx: &dyn Calls) -> Result<(), Error> {
        if !self.output[0].is_empty()
            || self.output[1].len() > CHUNK as usize - 2048
        {
            return Ok(());
        }
        if self.emit.is_some() {
            return self.fragment();
        }
        if !self.queue.is_empty() {
            return self.row(ctx);
        }
        if let Some(outcome) = self.outcomes.pop_front() {
            self.outcome(&outcome);
            return Ok(());
        }
        if !self.errors_done {
            return self.details(ctx);
        }
        if self.eof {
            self.status = Status::Exited(i64::from(self.code));
            return Ok(());
        }
        self.errors_done = false;
        self.matches(ctx)
    }

    fn matches(&mut self, ctx: &dyn Calls) -> Result<(), Error> {
        let len = u32::try_from(ENTRY * 32).map_err(|_| Error::Invalid)?;
        let bytes = match ops::read(ctx, self.matches, self.at, len) {
            Ok(bytes) => bytes,
            Err(Error::Busy) => return Ok(()),
            Err(error) => {
                let kept = ops::read(ctx, self.matches, self.at, len);
                self.after_error(ctx, error, kept);
                return Ok(());
            }
        };
        self.eof = bytes.is_empty();
        self.received(ctx, &bytes);
        Ok(())
    }

    fn after_error(
        &mut self,
        ctx: &dyn Calls,
        error: Error,
        kept: Result<Vec<u8>, Error>,
    ) {
        if let Ok(bytes) = kept
            && !bytes.is_empty()
        {
            self.received(ctx, &bytes);
            return;
        }
        self.code = 2;
        self.eof = true;
        self.diagnostic(&format!("grep: {error:?}\n"));
    }

    fn received(&mut self, ctx: &dyn Calls, bytes: &[u8]) {
        self.at += bytes.len() as u64;
        for found in entries(bytes) {
            let stamp = ops::info(ctx, found.over).map(|info| info.mtime);
            self.queue.push_back((found, stamp));
        }
    }

    fn details(&mut self, mut ctx: &dyn Calls) -> Result<(), Error> {
        let h = self.held.ok_or(Error::Closed)?;
        let page = directory::Call(&mut ctx, h).outcomes(self.first)?;
        self.first += page.items.len() as u64;
        self.outcomes.extend(page.items);
        self.errors_done = page.next == 0;
        Ok(())
    }

    fn outcome(&mut self, outcome: &directory::Outcome) {
        let reason = match outcome.reason {
            reovim_search_api::BINARY => "skipped binary file",
            reovim_search_api::NON_UTF8 => "skipped invalid UTF-8 file",
            _ => {
                self.code = 2;
                &outcome.error
            }
        };
        self.diagnostic(&format!("grep: {}: {reason}\n", outcome.path));
    }

    fn row(&mut self, ctx: &dyn Calls) -> Result<(), Error> {
        let (found, stamp) =
            self.queue.front().cloned().ok_or(Error::Invalid)?;
        if self.skipped == Some(found.over) {
            self.queue.pop_front();
            return Ok(());
        }
        if self.files {
            return self.file(ctx, &found);
        }
        let stamp = match stamp {
            Ok(stamp) => stamp,
            Err(error) => {
                self.line_failed(ctx, found.over, error);
                return Ok(());
            }
        };
        if self.line.as_ref().is_none_or(|line| line.over != found.over) {
            self.close_line(ctx);
            let line = Line::open(ctx, self.root, found.over, stamp);
            self.opened_line(found.over, line);
            return Ok(());
        }
        let line = self.line.as_mut().ok_or(Error::Invalid)?;
        let ready = line.locate(ctx, &found);
        if let Err(error) = ready {
            self.line_failed(ctx, found.over, error);
            return Ok(());
        }
        if !ready? {
            return Ok(());
        }
        self.code = match self.code {
            1 => 0,
            code => code,
        };
        self.emit = Some(Emit {
            header: format!(
                "{}:{}:{}:",
                line.path,
                line.number,
                line.column(found.at)
            )
            .into_bytes(),
            head: 0,
            text: 0,
        });
        self.fragment()
    }

    fn opened_line(&mut self, over: Rd, line: Result<Line, Error>) {
        match line {
            Ok(line) => self.line = Some(line),
            Err(error) => {
                self.skipped = Some(over);
                self.code = 2;
                self.diagnostic(&format!("grep: rd:{}: {error:?}\n", over.0));
            }
        }
    }

    fn line_failed(&mut self, ctx: &dyn Calls, over: Rd, error: Error) {
        self.skipped = Some(over);
        self.code = 2;
        self.diagnostic(&format!("grep: rd:{}: {error:?}\n", over.0));
        self.close_line(ctx);
    }

    fn file(
        &mut self,
        ctx: &dyn Calls,
        found: &search::Match,
    ) -> Result<(), Error> {
        self.queue.pop_front();
        self.code = match self.code {
            1 => 0,
            code => code,
        };
        if self.last == Some(found.over) {
            return Ok(());
        }
        self.last = Some(found.over);
        let absolute = ops::where_is(ctx, found.over)?;
        let prefix = format!("{}/", ops::where_is(ctx, self.root)?);
        let path = absolute.strip_prefix(&prefix).unwrap_or(&absolute);
        self.output[0].extend(path.as_bytes());
        self.output[0].push_back(b'\n');
        Ok(())
    }

    fn fragment(&mut self) -> Result<(), Error> {
        let line = self.line.as_ref().ok_or(Error::Invalid)?;
        let emit = self.emit.as_mut().ok_or(Error::Invalid)?;
        let head = (emit.header.len() - emit.head).min(CHUNK as usize);
        self.output[0].extend(&emit.header[emit.head..emit.head + head]);
        emit.head += head;
        let room = CHUNK as usize - head;
        let size = (line.text().len() - emit.text).min(room);
        self.output[0].extend(&line.text()[emit.text..emit.text + size]);
        emit.text += size;
        if emit.text == line.text().len()
            && self.output[0].len() < CHUNK as usize
        {
            self.output[0].push_back(b'\n');
            self.emit = None;
            self.queue.pop_front();
        }
        Ok(())
    }

    fn diagnostic(&mut self, text: &str) {
        self.output[1].extend(text.as_bytes());
    }

    fn refused(&mut self, error: Error) {
        self.code = 2;
        self.status = Status::Exited(2);
        self.diagnostic(&format!("grep: {error:?}\n"));
    }

    fn close_line(&mut self, ctx: &dyn Calls) {
        if let Some(line) = self.line.take() {
            line.close(ctx);
        }
    }

    pub fn close(&mut self, ctx: &dyn Calls) {
        self.close_line(ctx);
        if let Some(held) = self.held.take() {
            let _ = ops::close(ctx, self.matches);
            let _ = ops::close(ctx, held);
        }
    }
}

#[cfg(test)]
mod tests;
