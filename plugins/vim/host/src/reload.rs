//! File commands use the draft's guarded source refresh.

use super::{Calls, E37, Editor, Error, Handle, Rd, Rights, String, ops};
use alloc::{format, string::ToString};
use reovim_client_api::{draft, outside};
use reovim_sdk::decode;
use reovim_text_api::history;

impl Editor {
    pub(super) fn discard_busy(
        &self,
        mut ctx: &dyn Calls,
        rd: Rd,
    ) -> Result<bool, Error> {
        let h = ctx.open(rd, Rights::READ)?;
        let status = draft::Call(&mut ctx, h).status();
        ops::close(ctx, h)?;
        let status = status?;
        let busy = status.pending
            || status.uncertain
            || self.writing.borrow().is_some();
        if busy {
            self.fails("Cannot discard while a flush or save is pending");
        }
        Ok(busy)
    }

    pub(super) fn discard_all(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let listed = self.listed(ctx)?;
        let mut busy = false;
        for item in &listed {
            busy |= self.discard_busy(ctx, item.draft)?;
        }
        if busy {
            return Ok(());
        }
        for item in listed {
            self.discard_modified(ctx, item.draft)?;
        }
        self.ended(ctx, 0)
    }

    pub(super) fn discard_modified(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
    ) -> Result<(), Error> {
        if super::unsaved_draft(ctx, rd)? {
            self.discard_file(ctx, rd)?;
        }
        Ok(())
    }

    pub(super) fn discard_file(
        &self,
        mut ctx: &dyn Calls,
        rd: Rd,
    ) -> Result<(), Error> {
        let mounted = self.mounted_file(rd);
        let rd = mounted.as_ref().map_or(rd, |(original, _)| *original);
        let Some(source) = super::draft_source(ctx, rd)? else {
            return Ok(());
        };
        if !ops::info(ctx, rd)?.apis.contains(&outside::hash()) {
            return Ok(());
        }
        let h = ctx.open(rd, Rights::WRITE)?;
        let mut file = outside::Call(&mut ctx, h);
        let result = match mounted {
            Some((_, mount)) => file.abandon_view(mount),
            None => file.abandon(),
        };
        ops::close(ctx, h)?;
        if result == Err(Error::Stale) {
            let root =
                ops::where_is(ctx, self.root.get().unwrap_or(super::ROOT))?;
            let path = self.listed_path(ctx, &root, source)?;
            let message = format!("\"{path}\" kept: changed by another client");
            super::logged(ctx, 4, &message)?;
            self.says(&message);
            return Ok(());
        }
        result
    }

    pub(super) fn checktime(&self, ctx: &dyn Calls) -> Result<String, Error> {
        self.refresh_directory(ctx, None)?;
        let mut report = Report::default();
        for item in self.listed(ctx)? {
            report.record(&item.path, self.check_file(ctx, item.draft));
        }
        Ok(report.warning.unwrap_or(report.message))
    }

    pub(super) fn reopen_file(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
    ) -> Result<(), Error> {
        match self.check_file(ctx, rd) {
            Ok(_) | Err(Error::Stale) => Ok(()),
            Err(error) => Err(error),
        }
    }

    fn check_file(&self, ctx: &dyn Calls, rd: Rd) -> Result<bool, Error> {
        if !ops::info(ctx, rd)?.apis.contains(&outside::hash()) {
            return Ok(false);
        }
        let h = ctx.open(rd, Rights::READ | Rights::WRITE)?;
        let result = self.check_open(ctx, rd, h);
        ops::close(ctx, h)?;
        result
    }

    fn check_open(
        &self,
        mut ctx: &dyn Calls,
        rd: Rd,
        h: Handle,
    ) -> Result<bool, Error> {
        if !outside::Call(&mut ctx, h).changed()? {
            return Ok(false);
        }
        if dirty(ctx, h)? {
            return Err(Error::Stale);
        }
        self.refresh_file(ctx, rd, h, false)?;
        Ok(true)
    }

    pub(super) fn edit_current(
        &self,
        ctx: &dyn Calls,
        bang: bool,
    ) -> Result<(), Error> {
        let stay = self.stay()?;
        if stay.stale.get()
            || self.vim.borrow().source().is_none()
            || !ops::info(ctx, stay.draft)?.apis.contains(&outside::hash())
        {
            return self.reload(ctx, bang);
        }
        let modified = dirty(ctx, stay.h)?;
        if modified && !bang {
            self.fails(E37);
            return Ok(());
        }
        self.refresh_file(ctx, stay.draft, stay.h, modified)
    }

    fn restore_line(&self, line: usize) {
        if self.vim.borrow().position().0 + 1 != line {
            self.vim.borrow_mut().open_locator(&line.to_string());
        }
    }

    fn refresh_file(
        &self,
        mut ctx: &dyn Calls,
        rd: Rd,
        h: Handle,
        discard: bool,
    ) -> Result<(), Error> {
        let generation = draft::Call(&mut ctx, h).generation()?;
        let job = if discard {
            outside::Call(&mut ctx, h).discard(generation)?
        } else {
            draft::Call(&mut ctx, h).refresh(generation)?
        };
        let reader = ctx.open(job, Rights::READ)?;
        let result = complete(ctx, reader);
        ops::close(ctx, reader)?;
        result?;
        if self.stay().is_ok_and(|stay| stay.draft == rd) {
            let line = self.vim.borrow().position().0 + 1;
            self.reloaded(ctx)?;
            self.restore_line(line);
        }
        Ok(())
    }
}

fn dirty(mut ctx: &dyn Calls, h: Handle) -> Result<bool, Error> {
    let tree = history::Call(&mut ctx, h).tree()?;
    Ok(tree.head != tree.published)
}

fn complete(ctx: &dyn Calls, reader: Handle) -> Result<(), Error> {
    // Two passes over the 64 MiB eager limit, plus admission and fences.
    for _ in 0..(2 * 4096 + 8) {
        let status: draft::Refresh = decode(&ops::read(ctx, reader, 0, 128)?)?;
        if status.done {
            return match status.error.as_str() {
                "" => Ok(()),
                "Stale" => Err(Error::Stale),
                "Gone" => Err(Error::Gone),
                "Denied" => Err(Error::Denied),
                "NoSpace" => Err(Error::NoSpace),
                "Unsupported" => Err(Error::Unsupported),
                _ => Err(Error::Invalid),
            };
        }
    }
    Err(Error::Busy)
}

#[derive(Default)]
struct Report {
    message: String,
    warning: Option<String>,
}

impl Report {
    fn record(&mut self, path: &str, result: Result<bool, Error>) {
        match result {
            Ok(false) => (),
            Ok(true) => {
                self.message = format!("\"{path}\" changed on disk, reloaded");
            }
            Err(Error::Stale) => {
                self.warning = Some(format!(
                    "W12: Warning: File \"{path}\" has changed and the \
                     buffer was changed in Vim as well"
                ));
            }
            Err(error) => {
                self.warning = Some(format!("checktime: {path}: {error:?}"));
            }
        }
    }
}
