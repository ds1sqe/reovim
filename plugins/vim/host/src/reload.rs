//! File commands use the draft's guarded source refresh.

use super::{Calls, E37, Editor, Error, Handle, Rd, Rights, String, ops};
use alloc::{format, string::ToString};
use core::fmt::Write as _;
use reovim_client_api::{draft, outside};
use reovim_sdk::decode;
use reovim_text_api::history;

const PENDING: &str = "Cannot discard while a flush or save is pending";

impl Editor {
    /// Take the warning to log after leaving the terminal frame.
    ///
    /// ```
    /// let editor = reovim_plugin_vim_host::Editor::new();
    /// assert_eq!(editor.take_exit_warning(), None);
    /// ```
    pub fn take_exit_warning(&self) -> Option<String> {
        self.exit_warning
            .take()
            .map(|names| format!("Changes to {names} may remain on the server"))
    }

    fn pending_discard(mut ctx: &dyn Calls, rd: Rd) -> Result<bool, Error> {
        let h = ctx.open(rd, Rights::READ)?;
        let status = draft::Call(&mut ctx, h).status();
        ops::close(ctx, h)?;
        let status = status?;
        Ok(status.pending || status.uncertain)
    }

    pub(super) fn discard_busy(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
    ) -> Result<bool, Error> {
        let busy =
            self.writing.borrow().is_some() || Self::pending_discard(ctx, rd)?;
        if busy {
            self.fails(PENDING);
        }
        Ok(busy)
    }

    pub(super) fn quit_pending(&self, ctx: &dyn Calls) -> Result<bool, Error> {
        let rd = self.stay()?.draft;
        if !Self::pending_discard(ctx, rd)? {
            return Ok(false);
        }
        let held = |draft| self.draft_names.borrow().contains_key(&draft);
        if self.current_directory().is_some()
            || !self.windows_call(ctx, |call| {
                super::window_commands::last_window(ctx, call)
            })?
            || self.repl_guard_origin(ctx, rd, false)?
            || super::other_unsaved(ctx, rd, held)?.is_some()
        {
            self.fails(PENDING);
        } else {
            self.warn_pending(rd);
            self.ended(ctx, super::Quit::Force)?;
        }
        Ok(true)
    }

    fn warn_pending(&self, rd: Rd) {
        let draft = self.mounted_file(rd).map_or(rd, |(original, _)| original);
        let names = self.file_names.borrow();
        let intended = self.draft_names.borrow();
        let name = names
            .get(&draft)
            .or_else(|| intended.get(&draft))
            .map_or("[No Name]", String::as_str);
        let mut warning = self.exit_warning.borrow_mut();
        let list = warning.get_or_insert_with(String::new);
        if !list.is_empty() {
            list.push_str(", ");
        }
        let _ = write!(list, "{name:?}");
    }

    pub(super) fn discard_at_exit(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
    ) -> Result<(), Error> {
        match self.discard_file(ctx, rd) {
            Err(Error::Busy) => {
                self.warn_pending(rd);
                Ok(())
            }
            result => result,
        }
    }

    pub(super) fn discard_all(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let list =
            reovim_sdk::cell::resolve(ctx, super::ROOT, "/self/dev/buffers")?;
        for rd in ops::children(ctx, list)? {
            self.discard_listed(ctx, rd)?;
        }
        self.ended(ctx, super::Quit::All(true))
    }

    fn discard_listed(&self, ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        if !super::bufferlist::listed(ctx, rd)?
            || super::draft_source(ctx, rd)?.is_none()
        {
            return Ok(());
        }
        if Self::pending_discard(ctx, rd)? {
            self.warn_pending(rd);
        } else if super::unsaved_draft(ctx, rd)? {
            self.discard_at_exit(ctx, rd)?;
        }
        Ok(())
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
            // Warnings in the shared log also reach every peer's row.
            super::logged(ctx, 5, &message)?;
            self.says(&message);
            return Ok(());
        }
        result
    }

    pub(super) fn checktime(&self, ctx: &dyn Calls) -> Result<String, Error> {
        let listing = self.check_listing(ctx);
        let mut report = Report::default();
        for item in self.listed(ctx)? {
            report.record(&item.path, self.check_file(ctx, item.draft));
        }
        let message = report.warning.unwrap_or(report.message);
        match listing? {
            Some(error) if message.is_empty() => Ok(error),
            Some(error) => Ok(format!("{error}; {message}")),
            None => Ok(message),
        }
    }

    pub(super) fn reopen_file(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
    ) -> Result<(), Error> {
        match self.check_file(ctx, rd) {
            Ok(_) | Err(Error::Stale | Error::Gone | Error::Denied) => Ok(()),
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
        match self.refresh_file(ctx, stay.draft, stay.h, modified) {
            Err(error) if source_error(error).is_some() => {
                let name = self
                    .where_source(ctx, true, self.vim.borrow().source(), None)?
                    .unwrap_or_default();
                self.fails(&file_failure(&name, error));
                Ok(())
            }
            result => result,
        }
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
    let now = history::Call(&mut ctx, h).current()?;
    Ok(now.head != now.published)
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
                self.warning = Some(file_failure(path, error));
            }
        }
    }
}

const fn source_error(error: Error) -> Option<&'static str> {
    match error {
        Error::Gone => Some("file gone"),
        Error::Denied => Some("permission denied"),
        Error::NoSpace => Some("file too large or not enough space"),
        _ => None,
    }
}

fn file_failure(path: &str, error: Error) -> String {
    source_error(error).map_or_else(
        || format!("checktime: {path}: {error:?}"),
        |reason| format!("\"{path}\": {reason}"),
    )
}
