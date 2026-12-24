//! Bounded Git work between input turns, with periodic index requeries.

use crate::{Git, Query, Served, Visibility, marks};
use alloc::{format, string::String, vec::Vec};
use core::cell::Cell;
use reovim_client_api::{chrome::notification, draft};
use reovim_git_api::{repository, result};
use reovim_kernel_interface::{Calls, Error, Handle, Kind, Rd, Rights};
use reovim_sdk::{cell, ops, walk::ROOT};
use reovim_text_api::{bytes, history};

const REQUERY: u64 = 1_000_000_000;

impl Git {
    /// Whether a returning file has another comparison step pending.
    ///
    /// ```
    /// let git = reovim_plugin_git::Git::new();
    /// assert!(!git.returning());
    /// ```
    #[must_use]
    pub fn returning(&self) -> bool {
        self.served.borrow().iter().any(|s| s.returning() && s.query.is_some())
    }

    /// Advance one returning file's due comparison, then give one other
    /// shown or busy file a bounded slice.
    ///
    /// Call only between input turns, never while constructing a frame.
    /// `now` is monotonic nanoseconds. Shown files are due for an index
    /// requery each second or when their committed Buffer changes.
    ///
    /// # Errors
    /// Structural discovery failures; per-Buffer faults enter messages.
    pub fn tick(&self, ctx: &dyn Calls, now: u64) -> Result<(), Error> {
        let mut served = core::mem::take(&mut *self.served.borrow_mut());
        reap(ctx, &mut served);
        self.served.replace(served);
        self.discover(ctx)?;
        let mut served = self.served.take();
        let returning = next(&served, &self.return_turn, |s| s.return_due(now));
        let ordinary = next(&served, &self.turn, |s| {
            !s.return_due(now)
                && (s.visibility != Visibility::Hidden || s.busy())
        });
        for at in [returning, ordinary].into_iter().flatten() {
            let entry = &mut served[at];
            self.advance(ctx, entry, now);
            self.blame_step(ctx, entry);
        }
        self.served.borrow_mut().extend(served);
        self.browse_step(ctx);
        Ok(())
    }

    fn advance(&self, ctx: &dyn Calls, served: &mut Served, now: u64) {
        let automatic = served.action.is_none() && served.preview.is_none();
        if served.visibility == Visibility::Hidden && automatic {
            return;
        }
        let returning = served.return_due(now);
        let step = self.step(ctx, served, now);
        if returning && (step.is_err() || served.query.is_none()) {
            served.visibility = Visibility::Shown;
        }
        let Err(error) = step else { return };
        close_query(ctx, served.query.take());
        served.due = now.saturating_add(REQUERY);
        let path = String::from_utf8_lossy(&served.path);
        let message = served
            .reason
            .take()
            .unwrap_or_else(|| format!("refresh Git {path}: {error:?}"));
        if !automatic {
            let _ = self.messages.push(ctx, 4, &message);
            return;
        }
        // The next requery asks again; a link in use is no fault to tell.
        if error == Error::Busy
            || served.refresh_failure.as_ref() == Some(&message)
        {
            return;
        }
        if error == Error::NoSpace {
            let _ = self.no_space(ctx, &path);
        } else {
            let _ = self.messages.push(ctx, 4, &message);
        }
        served.refresh_failure = Some(message);
    }

    pub(super) fn no_space(
        &self,
        mut ctx: &dyn Calls,
        name: &str,
    ) -> Result<(), Error> {
        let text = format!("Git: NoSpace {name}");
        let path = "/self/dev/regions/notification/view";
        let Ok(view) = cell::resolve(ctx, ROOT, path) else {
            return self.messages.push(ctx, 4, &text);
        };
        let h = ctx.open(view, Rights::WRITE)?;
        let result =
            notification::Call(&mut ctx, h).remember(notification::Entry {
                source: "git".into(),
                level: 4,
                text,
            });
        let _ = ops::close(ctx, h);
        result
    }

    fn step(
        &self,
        ctx: &dyn Calls,
        served: &mut Served,
        now: u64,
    ) -> Result<(), Error> {
        if served.action.is_some() {
            return self.action_step(ctx, served, now);
        }
        if served.preview.is_some() {
            return self.preview_step(ctx, served);
        }
        // The draft knows the Buffer's newest revision without the server.
        if served.query.is_none()
            && now < served.due
            && head(ctx, served.draft)? == served.revision
        {
            return Ok(());
        }
        let current = buffer_head(ctx, served.buffer)?;
        if current != served.revision {
            close_query(ctx, served.query.take());
            served.revision = current;
            served.due = now;
        }
        if served.query.is_some() {
            return collect(ctx, served);
        }
        if now < served.due {
            return Ok(());
        }
        let (_, repo) = served.repo;
        let rd =
            repository::Call(&mut &*ctx, repo).hunks(repository::File {
                path: served.path.clone(),
                buffer: served.buffer,
                expected: current,
            })?;
        let handle = ctx.open(rd, Rights::READ)?;
        served.query = Some(Query {
            rd,
            handle,
            revision: current,
            hunks: Vec::new(),
            first: 0,
            total: None,
            lines: alloc::vec![0],
            at: 0,
            length: None,
        });
        served.due = now.saturating_add(REQUERY);
        Ok(())
    }

    fn action_step(
        &self,
        ctx: &dyn Calls,
        served: &mut Served,
        now: u64,
    ) -> Result<(), Error> {
        let action = served.action.take().ok_or(Error::Invalid)?;
        let current = generation(ctx, served.draft);
        if current != Ok(action.generation) {
            let _ = ops::close(ctx, action.handle);
            served.reason = Some(String::from(concat!(
                "Git: draft changed; closed action observer. ",
                "A stage already committed may still finish; ",
                "refresh before retry.",
            )));
            return Err(current.err().unwrap_or(Error::Stale));
        }
        let outcome = result::Call(&mut &*ctx, action.handle).state();
        let outcome = match outcome {
            Ok(outcome) => outcome,
            Err(error) => {
                let _ = ops::close(ctx, action.handle);
                return Err(error);
            }
        };
        if !outcome.ready {
            served.action = Some(action);
            return Ok(());
        }
        ops::close(ctx, action.handle)?;
        if !outcome.error.is_empty() {
            return self.messages.push(
                ctx,
                4,
                &format!(
                    "Git action {}: {}",
                    String::from_utf8_lossy(&served.path),
                    outcome.error
                ),
            );
        }
        if action.reset && head(ctx, served.draft)? == action.revision {
            let h = ctx.open(served.draft, Rights::WRITE)?;
            let result = draft::Call(&mut &*ctx, h).reload();
            let _ = ops::close(ctx, h);
            result?;
        }
        served.due = now;
        close_query(ctx, served.query.take());
        self.messages.push(
            ctx,
            6,
            if action.reset { "Hunk reset" } else { "Hunk staged" },
        )
    }

    fn preview_step(
        &self,
        ctx: &dyn Calls,
        served: &mut Served,
    ) -> Result<(), Error> {
        let mut preview = served.preview.take().ok_or(Error::Invalid)?;
        let result = preview.step(ctx);
        match result {
            Ok(Some(text)) => {
                let _ = ops::close(ctx, preview.handle);
                self.messages.push(ctx, 6, &text)
            }
            Ok(None) => {
                served.preview = Some(preview);
                Ok(())
            }
            Err(error) => {
                let _ = ops::close(ctx, preview.handle);
                Err(error)
            }
        }
    }
}

impl Served {
    fn returning(&self) -> bool {
        self.visibility == Visibility::Returning
            && self.action.is_none()
            && self.preview.is_none()
    }

    fn return_due(&self, now: u64) -> bool {
        self.returning() && (self.query.is_some() || self.due <= now)
    }
}

fn next(
    served: &[Served],
    cursor: &Cell<usize>,
    eligible: impl Fn(&Served) -> bool,
) -> Option<usize> {
    let at = (0..served.len())
        .map(|offset| (cursor.get() + offset) % served.len())
        .find(|&at| eligible(&served[at]))?;
    cursor.set(at + 1);
    Some(at)
}

fn collect(ctx: &dyn Calls, served: &mut Served) -> Result<(), Error> {
    let query = served.query.as_mut().ok_or(Error::Invalid)?;
    let outcome = result::Call(&mut &*ctx, query.handle).state()?;
    if !outcome.ready {
        return Ok(());
    }
    if outcome.error == "NotRepository" {
        return quiet(ctx, served);
    }
    if !outcome.error.is_empty() {
        served.reason = Some(format!(
            "refresh Git {}: {}",
            String::from_utf8_lossy(&served.path),
            outcome.error
        ));
        return Err(error(&outcome.error));
    }
    if query.total.is_none_or(|total| query.first < total) {
        return page(ctx, query);
    }
    if !lines(ctx, served.buffer, query)? {
        return Ok(());
    }
    let changed = !marks::same(served.installed.as_ref(), query);
    close_query(ctx, served.installed.take());
    served.installed = served.query.take();
    served.refresh_failure = None;
    if changed {
        ctx.changed(served.looks, Kind::Modify)?;
    }
    // Preview and stage must use the new patch even with the same marks.
    ctx.changed(served.node, Kind::Modify)
}

fn quiet(ctx: &dyn Calls, served: &mut Served) -> Result<(), Error> {
    close_query(ctx, served.query.take());
    let old = served.installed.take();
    let had_marks = old.as_ref().is_some_and(|q| !q.hunks.is_empty());
    close_query(ctx, old);
    served.refresh_failure = None;
    if had_marks {
        ctx.changed(served.looks, Kind::Modify)?;
    }
    Ok(())
}

fn page(ctx: &dyn Calls, query: &mut Query) -> Result<(), Error> {
    let page = result::Call(&mut &*ctx, query.handle)
        .hunks(result::Page { first: query.first, count: 32 })?;
    if page.total > 16384 {
        return Err(Error::NoSpace);
    }
    query.total = Some(page.total);
    query.first += page.items.len() as u64;
    query.hunks.extend(page.items);
    Ok(())
}

fn lines(
    ctx: &dyn Calls,
    buffer: Rd,
    query: &mut Query,
) -> Result<bool, Error> {
    let h = ctx.open(buffer, Rights::READ)?;
    let result = capture_lines(ctx, h, query);
    let _ = ops::close(ctx, h);
    result
}

fn capture_lines(
    ctx: &dyn Calls,
    h: Handle,
    query: &mut Query,
) -> Result<bool, Error> {
    if query.length.is_none() {
        let snapshot = bytes::Call(&mut &*ctx, h).snapshot()?;
        if snapshot.revision != query.revision {
            return Err(Error::Stale);
        }
        query.length = Some(snapshot.length);
    }
    let length = query.length.ok_or(Error::Invalid)?;
    let len = (length - query.at).min(16384) as u32;
    let bytes = bytes::Call(&mut &*ctx, h).read(bytes::Read {
        expected: query.revision,
        at: query.at,
        len,
    })?;
    query.lines.extend(
        bytes
            .iter()
            .enumerate()
            .filter(|(_, b)| **b == b'\n')
            .map(|(at, _)| query.at + at as u64 + 1),
    );
    query.at += bytes.len() as u64;
    if query.lines.len() > 87382 {
        return Err(Error::NoSpace);
    }
    if query.at != length {
        return Ok(false);
    }
    if length > 0 && query.lines.last() == Some(&length) {
        query.lines.pop();
    }
    Ok(true)
}

pub fn buffer_head(ctx: &dyn Calls, rd: Rd) -> Result<u64, Error> {
    let h = ctx.open(rd, Rights::READ)?;
    let result =
        bytes::Call(&mut &*ctx, h).snapshot().map(|shape| shape.revision);
    let _ = ops::close(ctx, h);
    result
}

pub fn head(ctx: &dyn Calls, rd: Rd) -> Result<u64, Error> {
    let h = ctx.open(rd, Rights::READ)?;
    let result = history::Call(&mut &*ctx, h).current().map(|now| now.head);
    let _ = ops::close(ctx, h);
    result
}

pub fn generation(ctx: &dyn Calls, rd: Rd) -> Result<u64, Error> {
    let h = ctx.open(rd, Rights::READ)?;
    let result = draft::Call(&mut &*ctx, h).generation();
    let _ = ops::close(ctx, h);
    result
}

pub fn close_query(ctx: &dyn Calls, query: Option<Query>) {
    if let Some(query) = query {
        let _ = ops::close(ctx, query.handle);
    }
}

fn reap(ctx: &dyn Calls, served: &mut Vec<Served>) {
    served.retain_mut(|served| {
        if ops::info(ctx, served.draft).is_ok() {
            return true;
        }
        retire(ctx, served);
        false
    });
}

pub fn retire(ctx: &dyn Calls, served: &mut Served) {
    close_query(ctx, served.query.take());
    close_query(ctx, served.installed.take());
    if let Some(action) = served.action.take() {
        let _ = ops::close(ctx, action.handle);
    }
    if let Some(preview) = served.preview.take() {
        let _ = ops::close(ctx, preview.handle);
    }
    if let Some(blame) = served.blame.take() {
        let _ = ops::close(ctx, blame.handle);
    }
    let _ = ops::close(ctx, served.repo.1);
    let _ = ctx.unregister(served.node);
}

fn error(name: &str) -> Error {
    match name {
        "Stale" => Error::Stale,
        "Gone" => Error::Gone,
        "NoSpace" => Error::NoSpace,
        "Denied" => Error::Denied,
        "Busy" => Error::Busy,
        _ => Error::Unsupported,
    }
}
