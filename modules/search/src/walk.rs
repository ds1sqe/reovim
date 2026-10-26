//! One bounded owner turn of a directory query, sharing the Buffer matcher.

use alloc::collections::VecDeque;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use reovim_fs_api::scan;
use reovim_kernel_interface::{Calls, Error, Rd, Rights};
use reovim_pattern::Pattern;
use reovim_sdk::{cell, ops, source};
use reovim_search_api::{BINARY, FAILED, NON_UTF8, directory};
use reovim_search_api::{directory_progress::Progress, search};

use crate::fill::{self, Fill};

pub struct Walk {
    root: Rd,
    pattern: Pattern,
    token: String,
    paths: VecDeque<String>,
    scanned: bool,
    seen: u64,
    file: Option<File>,
    pub progress: Progress,
}

struct File {
    path: String,
    fill: Fill,
    found: Vec<search::Match>,
    overflow: bool,
}

#[derive(Default)]
pub struct Step {
    pub found: Vec<search::Match>,
    pub outcome: Option<directory::Outcome>,
    pub error: Option<Error>,
}

impl Walk {
    pub const fn new(root: Rd, pattern: Pattern) -> Self {
        Self {
            root,
            pattern,
            token: String::new(),
            paths: VecDeque::new(),
            scanned: false,
            seen: 0,
            file: None,
            progress: Progress {
                done: 0,
                total: 0,
                matched: 0,
                skipped: 0,
                failed: 0,
            },
        }
    }

    pub fn whole(&self) -> bool {
        self.scanned && self.paths.is_empty() && self.file.is_none()
    }

    pub fn close(&mut self, ctx: &dyn Calls) {
        if let Some(file) = self.file.take() {
            let _ = ops::close(ctx, file.fill.handle());
        }
    }

    pub fn step(
        &mut self,
        mut ctx: &dyn Calls,
        budget: usize,
        remaining: usize,
    ) -> Result<Step, Error> {
        if self.file.is_some() {
            return self.fill(ctx, budget, remaining);
        }
        if let Some(path) = self.paths.pop_front() {
            return Ok(self.open(ctx, path));
        }
        if self.scanned {
            return Ok(Step::default());
        }
        let h = ctx.open(self.root, Rights::READ)?;
        let page = scan::Call(&mut ctx, h)
            .scan(scan::Scan { root: self.root, from: self.token.clone() });
        let _ = ops::close(ctx, h);
        let page = page?;
        self.seen += page.paths.len() as u64;
        self.paths.extend(page.paths);
        self.token = page.next;
        self.scanned = self.token.is_empty();
        if self.scanned {
            self.progress.total = self.seen;
        }
        Ok(Step::default())
    }

    fn open(&mut self, ctx: &dyn Calls, path: String) -> Step {
        let mut over = Rd(0);
        let opened = cell::resolve(ctx, self.root, &path).and_then(|rd| {
            over = rd;
            leased(ctx, rd, self.pattern.clone())
        });
        match opened {
            Ok(fill) => {
                self.file = Some(File {
                    path,
                    fill,
                    found: Vec::new(),
                    overflow: false,
                });
                Step::default()
            }
            Err(error) => {
                self.outcome(path, over, FAILED, &format!("{error:?}"))
            }
        }
    }

    fn fill(
        &mut self,
        ctx: &dyn Calls,
        budget: usize,
        remaining: usize,
    ) -> Result<Step, Error> {
        let mut file = self.file.take().ok_or(Error::Invalid)?;
        let (found, outcome) = fill::slice(&mut file.fill, ctx, budget);
        let outcome = outcome.and_then(|()| validate(ctx, &file.fill));
        let room = remaining - file.found.len();
        let excess = found.len() > room;
        file.found.extend(found.into_iter().take(room));
        file.overflow |= excess;
        if outcome.is_ok() && !file.fill.whole() {
            self.file = Some(file);
            return Ok(Step::default());
        }
        let _ = ops::close(ctx, file.fill.handle());
        if let Err(error) = outcome {
            let (reason, error) = failure(error);
            return Ok(self.outcome(
                file.path,
                file.fill.source(),
                reason,
                &error,
            ));
        }
        if file.fill.binary() {
            return Ok(self.outcome(file.path, file.fill.source(), BINARY, ""));
        }
        self.progress.done += 1;
        self.progress.matched += file.found.len() as u64;
        Ok(Step {
            found: file.found,
            outcome: None,
            error: file.overflow.then_some(Error::NoSpace),
        })
    }

    fn outcome(
        &mut self,
        path: String,
        over: Rd,
        reason: u8,
        error: &str,
    ) -> Step {
        self.progress.done += 1;
        self.progress.skipped += u64::from(reason != FAILED);
        self.progress.failed += u64::from(reason == FAILED);
        Step {
            found: Vec::new(),
            error: None,
            outcome: Some(directory::Outcome {
                path,
                over,
                reason,
                error: error.into(),
            }),
        }
    }
}

fn leased(
    mut ctx: &dyn Calls,
    rd: Rd,
    pattern: Pattern,
) -> Result<Fill, Error> {
    let h = ctx.open(rd, Rights::READ)?;
    let lease = source::Call(&mut ctx, h).lease();
    let _ = ops::close(ctx, h);
    let lease = lease?;
    let h = ctx.open(lease.over, Rights::READ)?;
    Ok(Fill::leased(pattern, rd, h, lease.length))
}

fn failure(error: Error) -> (u8, String) {
    if error == Error::Invalid {
        (NON_UTF8, String::new())
    } else {
        (FAILED, format!("{error:?}"))
    }
}

fn validate(ctx: &dyn Calls, fill: &Fill) -> Result<(), Error> {
    if fill.whole() && !fill.binary() {
        ops::read(ctx, fill.handle(), 0, 0)?;
    }
    Ok(())
}
