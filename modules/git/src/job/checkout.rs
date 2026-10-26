//! A prepared repository identity hands off to separately owned native work.

use alloc::{boxed::Box, rc::Rc, vec::Vec};
use reovim_git_api::checkout::{self, Report};
use reovim_kernel_interface::{Calls, Error};

use super::{Answer, Failure, Held, Job, file};

pub struct Checkout {
    prepare: Option<Job>,
    scope: Option<Rc<crate::Scope>>,
    table: Rc<dyn checkout::Transactions>,
    native: Option<Box<dyn checkout::Transaction>>,
    accepted: bool,
    report: Option<Report>,
    pub(super) progressed: bool,
}

impl Checkout {
    pub fn new(prepare: Job, table: Rc<dyn checkout::Transactions>) -> Self {
        Self {
            prepare: Some(prepare),
            scope: None,
            table,
            native: None,
            accepted: false,
            report: None,
            progressed: true,
        }
    }

    pub fn scope(&self) -> Option<Rc<crate::Scope>> {
        self.scope.clone()
    }

    pub fn step(
        &mut self,
        ctx: &dyn Calls,
        held: &mut Held,
    ) -> Result<bool, Failure> {
        self.progressed = true;
        if self.prepare.is_some() {
            return self.prepare(ctx, held);
        }
        let native = self.native.as_mut().ok_or(Error::Gone)?;
        match native.poll() {
            checkout::Status::Pending => {
                self.progressed = false;
                Ok(false)
            }
            checkout::Status::Prepared => self.accept(),
            checkout::Status::Finished(report) => {
                validate(&report)?;
                held.claim(retained(&report))?;
                self.report = Some(report);
                Ok(true)
            }
        }
    }

    fn prepare(
        &mut self,
        ctx: &dyn Calls,
        held: &mut Held,
    ) -> Result<bool, Failure> {
        let prepare = self.prepare.as_mut().ok_or(Error::Gone)?;
        let done = prepare.step(ctx, held)?;
        self.progressed = prepare.progressed;
        self.scope = prepare.scope();
        if !done {
            return Ok(false);
        }
        let prepared = self.prepare.take().ok_or(Error::Gone)?.finish();
        let Answer::Target { reference, commit } = prepared else {
            return Err(Error::Invalid.into());
        };
        let scope = self.scope.as_ref().ok_or(Error::Gone)?;
        self.native = Some(
            self.table
                .begin(checkout::Request {
                    cwd: scope.root.clone(),
                    reference,
                    expected: file::hex(&commit.bytes),
                })
                .map_err(failure)?,
        );
        Ok(false)
    }

    fn accept(&mut self) -> Result<bool, Failure> {
        self.progressed = !self.accepted;
        if !self.accepted {
            self.native
                .as_mut()
                .ok_or(Error::Gone)?
                .commit()
                .map_err(failure)?;
            self.accepted = true;
        }
        Ok(false)
    }

    pub fn finish(self) -> Answer {
        Answer::Checkout { report: self.report.expect("checkout completed") }
    }
}

fn validate(report: &Report) -> Result<(), Error> {
    if report.error.len() > 32
        || report.detail.len() > 4096
        || report.output.len() > 65536
    {
        return Err(Error::NoSpace);
    }
    let Some(paths) = &report.blocked else {
        return Ok(());
    };
    if paths.len() > 4096 || paths.iter().map(Vec::len).sum::<usize>() > 65536 {
        return Err(Error::NoSpace);
    }
    for path in paths {
        crate::parse::path(path.strip_suffix(b"/").unwrap_or(path))?;
    }
    if paths.windows(2).any(|pair| pair[0] >= pair[1]) {
        return Err(Error::Invalid);
    }
    Ok(())
}

pub(super) fn retained(report: &Report) -> usize {
    let paths = report.blocked.as_ref().map_or(0, |paths| {
        paths.capacity() * core::mem::size_of::<Vec<u8>>()
            + paths.iter().map(Vec::capacity).sum::<usize>()
    });
    report.error.capacity()
        + report.detail.capacity()
        + report.output.capacity()
        + paths
}

fn failure(error: checkout::Failure) -> Failure {
    Failure { name: error.name, detail: error.detail }
}
