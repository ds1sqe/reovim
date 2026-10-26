//! Live grep advances only from the composition's explicit owner turn.

mod location;

use alloc::collections::VecDeque;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use reovim_client_api::chrome::{pick_owner, picker};
use reovim_kernel_interface::{Calls, Error, Handle, Rd, Rights};
use reovim_sdk::{cell, decode, ops, progress, walk::ROOT};
use reovim_search_api::{ENTRY, directory_progress, entries, search};

use crate::Editor;
use crate::picking::Choice;
pub use location::Location;
use location::Locator;

#[derive(Default)]
pub struct Grepping {
    active: bool,
    epoch: u64,
    query: Option<pick_owner::Query>,
    preview: Option<pick_owner::Choice>,
    job: Option<Job>,
}

struct Job {
    root: Rd,
    view: Rd,
    held: Handle,
    matches: Handle,
    progress: Rd,
    at: u64,
    queue: VecDeque<(search::Match, u64)>,
    locator: Option<Locator>,
    eof: bool,
    count: u64,
    bytes: usize,
    status: String,
}

impl Grepping {
    pub fn start(&mut self) {
        self.active = true;
        self.epoch = 0;
        self.query = None;
        self.preview = None;
    }

    pub fn stop(&mut self) {
        self.active = false;
        self.query = None;
        self.preview = None;
    }

    pub fn query(&mut self, query: pick_owner::Query) -> bool {
        if !self.active || query.epoch < self.epoch {
            return false;
        }
        self.epoch = query.epoch;
        self.query = Some(query);
        self.preview = None;
        true
    }

    pub const fn preview(&mut self, choice: pick_owner::Choice) {
        if self.active && choice.epoch == self.epoch {
            self.preview = Some(choice);
        }
    }

    const fn current(&self, epoch: u64) -> bool {
        self.active && self.epoch == epoch
    }
}

impl Editor {
    pub(super) fn grep_open(&self, mut ctx: &dyn Calls) -> Result<(), Error> {
        let root = self.cwd.get().unwrap_or(ROOT);
        if !ops::info(ctx, root)?.apis.contains(&reovim_fs_api::scan::hash()) {
            return Err(Error::Unsupported);
        }
        let door = cell::resolve(ctx, ROOT, "/self/picker/open")?;
        let h = ctx.open(door, Rights::WRITE)?;
        self.grepping.borrow_mut().start();
        let result = picker::Call(&mut ctx, h).start(picker::Start {
            owner: self.stay()?.cells.pick,
            prompt: "Grep> ".into(),
            live: true,
        });
        ops::close(ctx, h)?;
        if result.is_err() {
            self.grepping.borrow_mut().stop();
        }
        let epoch = result?;
        let mut picking = self.picking.borrow_mut();
        picking.active = true;
        picking.epoch = epoch;
        Ok(())
    }

    /// Advance at most one Search slice, coordinate window or preview read.
    /// Call after admitting input, outside input routing and frame painting.
    /// Returns whether another owner turn has pending work.
    ///
    /// ```
    /// let editor = reovim_plugin_vim_host::Editor::default();
    /// let _ = editor;
    /// ```
    pub fn pick_tick(&self, ctx: &dyn Calls) -> bool {
        let (active, epoch, query, preview, mut job) = {
            let mut grep = self.grepping.borrow_mut();
            (
                grep.active,
                grep.epoch,
                grep.query.take(),
                grep.preview.take(),
                grep.job.take(),
            )
        };
        if !active {
            close(ctx, job);
            return false;
        }
        let result = if let Some(query) = query {
            self.grep_query(ctx, &query, &mut job)
        } else if let Some(preview) = preview {
            self.grep_preview(ctx, &preview)
        } else {
            self.grep_step(ctx, epoch, &mut job)
        };
        if let Err(error) = result {
            close(ctx, job.take());
            let _ = self.grep_replace(
                ctx,
                epoch,
                false,
                format!("Search refused: {error:?}"),
            );
        }
        let mut grep = self.grepping.borrow_mut();
        if !grep.active || grep.epoch != epoch {
            drop(grep);
            close(ctx, job);
            return true;
        }
        let more = grep.query.is_some()
            || grep.preview.is_some()
            || job.as_ref().is_some_and(|job| !job.finished());
        grep.job = job;
        more
    }

    fn grep_query(
        &self,
        ctx: &dyn Calls,
        query: &pick_owner::Query,
        job: &mut Option<Job>,
    ) -> Result<(), Error> {
        if query.text.is_empty() {
            close(ctx, job.take());
            return self.grep_replace(ctx, query.epoch, true, String::new());
        }
        let root = self.cwd.get().unwrap_or(ROOT);
        let changed = match job.as_mut() {
            Some(held) if held.root == root => held.seek(ctx, &query.text),
            _ => {
                close(ctx, job.take());
                Job::open(ctx, root, &query.text)
                    .map(|opened| *job = Some(opened))
            }
        };
        if let Err(error) = changed {
            close(ctx, job.take());
            return self.grep_replace(
                ctx,
                query.epoch,
                false,
                format!("Pattern refused: {error:?}"),
            );
        }
        if !self.grepping.borrow().current(query.epoch) {
            return Ok(());
        }
        self.picking.borrow_mut().choices.clear();
        self.grep_replace(ctx, query.epoch, true, "Searching...".into())
    }

    fn grep_replace(
        &self,
        ctx: &dyn Calls,
        epoch: u64,
        valid: bool,
        status: String,
    ) -> Result<(), Error> {
        self.grep_publish(ctx, |call, owner| {
            call.replace(picker::Replacement {
                owner,
                epoch,
                items: Vec::new(),
                done: !valid || status.is_empty(),
                valid,
                status,
            })
        })
    }

    fn grep_publish(
        &self,
        mut ctx: &dyn Calls,
        action: impl FnOnce(
            &mut picker::Call<'_, &dyn Calls>,
            Rd,
        ) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let owner = self.stay()?.cells.pick;
        let door = cell::resolve(ctx, ROOT, "/self/picker/open")?;
        let h = ctx.open(door, Rights::WRITE)?;
        let result = action(&mut picker::Call(&mut ctx, h), owner);
        ops::close(ctx, h)?;
        result
    }

    fn grep_step(
        &self,
        ctx: &dyn Calls,
        epoch: u64,
        job: &mut Option<Job>,
    ) -> Result<(), Error> {
        let Some(held) = job.as_mut() else { return Ok(()) };
        if held.finished() {
            return Ok(());
        }
        let item = held.step(ctx)?;
        if !self.grepping.borrow().current(epoch) {
            return Ok(());
        }
        if let Some(location) = item.as_ref()
            && (held.count == 16_384
                || held.bytes + location.label().len() + 16 > 16 * 1024 * 1024)
        {
            self.grep_limit(ctx, epoch)?;
            close(ctx, job.take());
            return Ok(());
        }
        let mut items = Vec::new();
        if let Some(location) = item {
            let label = location.label();
            let id = held.count;
            held.count += 1;
            held.bytes += label.len() + 16;
            items.push(picker::Item { id, text: label, doc: String::new() });
            self.picking
                .borrow_mut()
                .choices
                .insert(id, Choice::Match(location));
        }
        let status = held.status(ctx)?;
        if items.is_empty() && status == held.status {
            return Ok(());
        }
        held.status.clone_from(&status);
        let done = held.finished();
        self.grep_publish(ctx, |call, owner| {
            call.append(picker::Batch { owner, epoch, items, done, status })
        })
    }

    fn grep_limit(&self, ctx: &dyn Calls, epoch: u64) -> Result<(), Error> {
        self.grep_publish(ctx, |call, owner| {
            call.append(picker::Batch {
                owner,
                epoch,
                items: Vec::new(),
                done: true,
                status: "NoSpace: result limit; refine query".into(),
            })
        })
    }

    fn grep_preview(
        &self,
        ctx: &dyn Calls,
        choice: &pick_owner::Choice,
    ) -> Result<(), Error> {
        let location = match self.picking.borrow().choices.get(&choice.id) {
            Some(Choice::Match(location)) => location.clone(),
            _ => return Ok(()),
        };
        let text = location
            .preview(ctx)
            .unwrap_or_else(|error| format!("Preview refused: {error:?}"));
        self.grep_publish(ctx, |call, owner| {
            call.preview(picker::Preview {
                owner,
                epoch: choice.epoch,
                id: choice.id,
                text,
            })
        })
    }

    pub(super) fn grep_choose(
        &self,
        ctx: &dyn Calls,
        location: &Location,
    ) -> Result<(), Error> {
        location.validate(ctx)?;
        let locator = format!("{}:{}", location.line, location.column);
        if self.vim.borrow().source() == Some(location.over) {
            let effect = self.vim.borrow_mut().goto(&locator);
            return self.act(ctx, effect);
        }
        self.shown(ctx, location.over, "", false, "", &locator).map(drop)
    }
}

impl Job {
    fn open(
        mut ctx: &dyn Calls,
        root: Rd,
        pattern: &str,
    ) -> Result<Self, Error> {
        let open = cell::resolve(ctx, ROOT, "/module/search/open")?;
        let h = ctx.open(open, Rights::WRITE)?;
        let result = search::Call(&mut ctx, h).open(search::Open {
            source: root,
            pattern: pattern.into(),
            ignorecase: true,
            smartcase: true,
            from: 0,
        });
        ops::close(ctx, h)?;
        let view = result?;
        let held = ctx.open(view, Rights::READ)?;
        let loaded = || {
            let matches = cell::resolve(ctx, view, "matches")?;
            let progress = cell::resolve(ctx, view, "progress")?;
            Ok(Self {
                root,
                view,
                held,
                matches: ctx.open(matches, Rights::READ)?,
                progress,
                at: 0,
                queue: VecDeque::new(),
                locator: None,
                eof: false,
                count: 0,
                bytes: 4,
                status: String::new(),
            })
        };
        loaded().inspect_err(|_| {
            let _ = ops::close(ctx, held);
        })
    }

    fn seek(
        &mut self,
        mut ctx: &dyn Calls,
        pattern: &str,
    ) -> Result<(), Error> {
        let open = cell::resolve(ctx, ROOT, "/module/search/open")?;
        let h = ctx.open(open, Rights::WRITE)?;
        let result = search::Call(&mut ctx, h).seek(search::Seek {
            view: self.view,
            pattern: pattern.into(),
            ignorecase: true,
            smartcase: true,
            from: 0,
        });
        ops::close(ctx, h)?;
        result?;
        self.progress = cell::resolve(ctx, self.view, "progress")?;
        self.at = 0;
        self.queue.clear();
        self.close_locator(ctx);
        self.eof = false;
        self.count = 0;
        self.bytes = 4;
        self.status.clear();
        Ok(())
    }

    fn finished(&self) -> bool {
        self.eof && self.queue.is_empty()
    }

    fn step(&mut self, ctx: &dyn Calls) -> Result<Option<Location>, Error> {
        if let Some((next, stamp)) = self.queue.front().cloned() {
            return self.located(ctx, &next, stamp);
        }
        if self.eof {
            return Ok(None);
        }
        match ops::read(
            ctx,
            self.matches,
            self.at,
            u32::try_from(ENTRY * 32).map_err(|_| Error::Invalid)?,
        ) {
            Ok(bytes) => {
                self.eof = bytes.is_empty();
                self.at += bytes.len() as u64;
                self.queue.extend(stamped(ctx, &bytes)?);
            }
            Err(Error::Busy) => {}
            Err(error) => return Err(error),
        }
        Ok(None)
    }

    fn located(
        &mut self,
        ctx: &dyn Calls,
        next: &search::Match,
        stamp: u64,
    ) -> Result<Option<Location>, Error> {
        if self.locator.as_ref().is_none_or(|it| it.over != next.over) {
            self.close_locator(ctx);
            self.locator =
                Some(Locator::open(ctx, self.root, next.over, stamp)?);
            return Ok(None);
        }
        let locator = self.locator.as_mut().ok_or(Error::Closed)?;
        let location = locator.locate(ctx, next)?;
        if location.is_some() {
            self.queue.pop_front();
        }
        Ok(location)
    }

    fn status(&self, ctx: &dyn Calls) -> Result<String, Error> {
        let info = ops::info(ctx, self.progress)?;
        if !info.apis.contains(&directory_progress::hash()) {
            return Err(Error::Invalid);
        }
        let value: directory_progress::Progress =
            decode(&ops::bytes(ctx, self.progress)?)?;
        let eta = progress::eta(
            &info,
            &progress::Progress { done: value.done, total: value.total },
        )
        .map_or_else(|| "?".into(), |eta| format!("{}ms", eta / 1_000_000));
        let total = if value.total == 0 {
            "?".into()
        } else {
            format!("{}", value.total)
        };
        Ok(format!(
            "{} found; {}/{total} files; ETA {eta}; {} skipped, {} failed{}",
            value.matched,
            value.done,
            value.skipped,
            value.failed,
            if self.finished() { "; done" } else { "" }
        ))
    }

    fn close_locator(&mut self, ctx: &dyn Calls) {
        if let Some(locator) = self.locator.take() {
            locator.close(ctx);
        }
    }
}

fn close(ctx: &dyn Calls, job: Option<Job>) {
    if let Some(mut job) = job {
        job.close_locator(ctx);
        let _ = ops::close(ctx, job.matches);
        let _ = ops::close(ctx, job.held);
    }
}

fn stamped(
    ctx: &dyn Calls,
    bytes: &[u8],
) -> Result<Vec<(search::Match, u64)>, Error> {
    entries(bytes)
        .into_iter()
        .map(|found| {
            let stamp = ops::info(ctx, found.over)?.mtime;
            Ok((found, stamp))
        })
        .collect()
}
