//! Directory sources installed in ordinary read-only editor windows.

mod input;

use crate::{Editor, NONE, Stay, drafted};
use alloc::{collections::BTreeMap, string::String, vec::Vec};
use core::cell::{Cell, RefCell};
use reovim_client_api::{directory, open, window, windows::windows};
use reovim_kernel_interface::{Calls, Error, Rd, Rights};
use reovim_sdk::{encode, ops};

#[derive(Default)]
pub struct Directories {
    provider: Cell<Option<Rd>>,
    pending_error: RefCell<Option<(Rd, String)>>,
    failure: Cell<Option<(Rd, u64)>>,
    initial: Cell<Option<Rd>>,
    after_init: RefCell<Option<StartupListing>>,
    visible: RefCell<BTreeMap<Rd, Listing>>,
    pub(super) entered: Cell<bool>,
    pub(super) creating: Cell<Option<Rd>>,
}

struct StartupListing {
    directory: Rd,
    line: u64,
    origin: Rd,
    pending: Option<(Rd, open::Ask)>,
}

#[derive(Clone)]
struct Previous {
    file: open::Ask,
    tool: Option<open::Ask>,
}

struct Listing {
    tab: Rd,
    window: Rd,
    directory: Rd,
    source: Rd,
    spans: Vec<window::Span>,
    previous: Option<Previous>,
}

impl Editor {
    /// Select a directory listing provider and an optional startup directory.
    ///
    /// ```
    /// use reovim_kernel_interface::Rd;
    /// let editor = reovim_plugin_vim_host::Editor::new();
    /// editor.directory_provider(Rd(10), Some(Rd(20)));
    /// assert!(editor.text().is_empty());
    /// ```
    pub fn directory_provider(&self, provider: Rd, initial: Option<Rd>) {
        self.directories.provider.set(Some(provider));
        self.directories.initial.set(initial);
    }

    pub(super) fn startup_directory(
        &self,
        ctx: &dyn Calls,
    ) -> Result<(), Error> {
        let Some(dir) = self.directories.initial.take() else { return Ok(()) };
        if !self.open_directory(ctx, dir, false)? {
            self.publish_message(ctx)?;
        }
        Ok(())
    }

    pub(super) const fn serves_directories(&self) -> bool {
        self.directories.provider.get().is_some()
    }

    fn listing_call<T, F>(
        &self,
        mut ctx: &dyn Calls,
        run: F,
    ) -> Result<T, Error>
    where
        F: FnOnce(&mut directory::Call<'_, &dyn Calls>) -> Result<T, Error>,
    {
        let rd = self.directories.provider.get().ok_or(Error::Unsupported)?;
        let h = ctx.open(rd, Rights::READ.union(Rights::WRITE))?;
        let result = run(&mut directory::Call(&mut ctx, h));
        ops::close(ctx, h)?;
        result
    }

    pub(super) fn toggle_directory(
        &self,
        ctx: &dyn Calls,
    ) -> Result<String, Error> {
        let current = self.windows_call(ctx, read_current)?;
        let existing =
            self.tab_listing(current.tab, |s| (s.window, s.previous.clone()));
        match existing {
            Some((window, previous)) if window == current.window => {
                self.dismiss_directory(ctx, window, previous)?;
            }
            Some((window, previous)) => {
                let origin = self.focus_directory(ctx, &current, window)?;
                self.remember_origin(ctx, window, origin, previous.is_none())?;
            }
            None => {
                self.open_directory(ctx, self.here(ctx)?, false)?;
            }
        }
        Ok(String::new())
    }

    pub(super) fn close_listing(&self, ctx: &dyn Calls) -> Result<bool, Error> {
        let Some((window, previous)) =
            self.active_listing(|s| (s.window, s.previous.clone()))
        else {
            return Ok(false);
        };
        self.dismiss_directory(ctx, window, previous)?;
        Ok(true)
    }

    fn dismiss_directory(
        &self,
        ctx: &dyn Calls,
        window: Rd,
        previous: Option<Previous>,
    ) -> Result<(), Error> {
        let Some(previous) = previous else {
            return self.windows_call(ctx, |c| c.close(window));
        };
        let stay = self.stay()?;
        match ops::info(ctx, previous.file.target) {
            Err(error) if crate::missing(error) => {
                let list = self.listed(ctx)?;
                let source = self.vim.borrow().source();
                return self.close_current(ctx, stay.draft, source, &list);
            }
            result => result?,
        };
        let draft = previous.file.target;
        self.request_show(ctx, &stay, previous.file)?;
        stay.tool_after_dismiss.set(previous.tool.map(|ask| (draft, ask)));
        Ok(())
    }

    fn focus_directory(
        &self,
        ctx: &dyn Calls,
        current: &windows::Current,
        window: Rd,
    ) -> Result<Rd, Error> {
        if window == current.window {
            return Ok(NONE);
        }
        self.windows_call(ctx, |call| {
            let origin = call.destination(current.window)?;
            call.focus(windows::Focus { window, direction: String::new() })?;
            Ok(origin)
        })
    }

    fn remember_origin(
        &self,
        ctx: &dyn Calls,
        window: Rd,
        origin: Rd,
        placed: bool,
    ) -> Result<(), Error> {
        if !placed {
            return Ok(());
        }
        self.windows_call(ctx, |call| {
            let prior = call.inspect(window)?;
            call.refresh(windows::Refresh {
                window,
                origin,
                title: prior.title,
                content_lines: prior.content_lines,
            })
        })
    }

    pub(super) fn open_directory(
        &self,
        ctx: &dyn Calls,
        dir: Rd,
        bang: bool,
    ) -> Result<bool, Error> {
        let result = self.open_directory_at(ctx, dir, bang, 0, None);
        self.listing_result(ctx, dir, result)
    }

    fn listing_error(&self, dir: Rd, text: String) {
        self.fails(&text);
        self.directories.pending_error.replace(Some((dir, text)));
    }

    pub(super) fn publish_notice(
        &self,
        ctx: &dyn Calls,
        level: u8,
        text: &str,
    ) -> Result<(), Error> {
        let pending = self.directories.pending_error.take();
        let stream = self.messages.borrow();
        stream.push(ctx, level, text)?;
        // A command may have replaced the error or combined it with
        // another report. Only the standalone notice belongs to the list.
        if let Some((dir, error)) = pending
            && text == error
        {
            self.directories.failure.set(Some((dir, stream.sequence())));
        }
        Ok(())
    }

    fn listing_ready(&self, ctx: &dyn Calls, dir: Rd) -> Result<(), Error> {
        if let Some((rd, seq)) = self.directories.failure.get()
            && rd == dir
        {
            self.directories.failure.set(None);
            self.messages.borrow().dismiss(ctx, seq)?;
        }
        Ok(())
    }

    fn listing_result(
        &self,
        ctx: &dyn Calls,
        dir: Rd,
        result: Result<bool, Error>,
    ) -> Result<bool, Error> {
        match result {
            Ok(false) => Ok(false),
            Ok(true) => self.listing_ready(ctx, dir).map(|()| true),
            Err(error) => {
                let operation = crate::named(ctx, dir).map_or_else(
                    |_| String::from("list directory"),
                    |name| alloc::format!("list directory {name}"),
                );
                self.listing_error(
                    dir,
                    alloc::format!("{operation}: {error:?}"),
                );
                Ok(false)
            }
        }
    }

    pub(super) fn prepare_directory_init(
        &self,
        ctx: &dyn Calls,
    ) -> Result<(), Error> {
        if let Some(directory) = self.current_directory() {
            let line = self.vim.borrow().position().0 as u64 + 1;
            self.close_listing(ctx)?;
            self.directories.after_init.replace(Some(StartupListing {
                directory,
                line,
                origin: self.stay()?.window,
                pending: None,
            }));
        }
        Ok(())
    }

    pub(super) fn request_show(
        &self,
        ctx: &dyn Calls,
        stay: &Stay,
        ask: open::Ask,
    ) -> Result<(), Error> {
        let pending = self
            .directories
            .after_init
            .borrow()
            .is_some()
            .then(|| (stay.window, ask.clone()));
        stay.surface.region()?.asks(ctx, ask)?;
        stay.asked.set(true);
        if let Some(listing) = self.directories.after_init.borrow_mut().as_mut()
        {
            listing.pending = pending;
        }
        Ok(())
    }

    pub(super) fn finish_directory_init(
        &self,
        ctx: &dyn Calls,
    ) -> Result<(), Error> {
        let Some(mut listing) = self.directories.after_init.take() else {
            return Ok(());
        };
        let stay = self.stay()?;
        // A Vim file or listing must finish rebinding its draft first.
        if stay.asked.get()
            && listing.pending.as_ref().is_some_and(|(window, ask)| {
                *window == stay.window
                    && matches!(ask.plugin.as_str(), "" | "vim")
            })
            && self.vim.borrow().explorer_place() == "window"
        {
            self.directories.after_init.replace(Some(listing));
            return Ok(());
        }
        let tool = listing
            .pending
            .take()
            .filter(|(_, ask)| !matches!(ask.plugin.as_str(), "" | "vim"));
        let opened = self.open_directory_at(
            ctx,
            listing.directory,
            false,
            listing.line,
            tool,
        );
        let failed = opened.is_err();
        let opened = self.listing_result(ctx, listing.directory, opened)?;
        if failed {
            self.publish_message(ctx)?;
        } else if !opened {
            // Keep the refusal after the init diagnostics, even in a new tool.
            let vim = self.vim.borrow();
            let (seq, level, text) = vim.notice();
            crate::logged(ctx, level, text)?;
            self.message_seq.set(seq);
        }
        if stay.window == listing.origin {
            return Ok(());
        }
        let focus =
            windows::Focus { window: stay.window, direction: String::new() };
        self.windows_call(ctx, |c| c.focus(focus)).map(drop)
    }

    fn open_directory_at(
        &self,
        ctx: &dyn Calls,
        dir: Rd,
        bang: bool,
        line: u64,
        tool: Option<(Rd, open::Ask)>,
    ) -> Result<bool, Error> {
        let current = self.windows_call(ctx, read_current)?;
        let existing = self.tab_listing(current.tab, |s| (s.window, s.source));
        if let Some((window, source)) = existing {
            let origin = self.focus_directory(ctx, &current, window)?;
            let stay = self.stay()?;
            self.relist_directory(ctx, &stay, dir, source, origin)?;
            self.reloaded(ctx)?;
            self.vim.borrow_mut().goto("1");
            return Ok(true);
        }
        if self.vim.borrow().explorer_place() == "window"
            && !self.can_leave_for(
                ctx,
                self.show_stay(ctx)?.as_ref(),
                true,
                "",
                bang,
            )?
        {
            return Ok(false);
        }
        let listed = self.listing_call(ctx, |c| c.list(dir))?;
        let source = listed.source;
        let mut draft = NONE;
        let result = (|| {
            draft = drafted(ctx, Some(source))?;
            let owner = ops::lookup(ctx, draft, "owner")?;
            ops::put(ctx, owner, encode(&source))?;
            let title = ops::info(ctx, dir)?.name.unwrap_or_else(|| "/".into());
            let ask = open::Ask {
                target: draft,
                plugin: "vim".into(),
                name: title,
                line,
                locator: String::new(),
            };
            let (window, previous) =
                self.display_directory(ctx, &current, ask, listed.lines)?;
            let previous = previous.map(|file| Previous {
                file,
                tool: tool.filter(|(w, _)| *w == window).map(|(_, ask)| ask),
            });
            self.directories.visible.borrow_mut().insert(
                draft,
                Listing {
                    tab: current.tab,
                    window,
                    directory: dir,
                    source,
                    spans: listed.spans,
                    previous,
                },
            );
            Ok(())
        })();
        if result.is_err() {
            self.retire_listing(ctx, draft, source)?;
        }
        result.map(|()| true)
    }

    fn display_directory(
        &self,
        ctx: &dyn Calls,
        current: &windows::Current,
        ask: open::Ask,
        lines: u64,
    ) -> Result<(Rd, Option<open::Ask>), Error> {
        let origin =
            self.windows_call(ctx, |c| c.destination(current.window))?;
        let place = self.vim.borrow().explorer_place();
        if place == "window" {
            let stay = self.show_stay(ctx)?;
            let mut previous = stay.surface.region()?.ask(ctx)?;
            previous.target = stay.draft;
            previous.plugin = "vim".into();
            let focus =
                windows::Focus { window: origin, direction: String::new() };
            self.windows_call(ctx, |call| call.focus(focus))?;
            self.request_show(ctx, &stay, ask)?;
            return Ok((origin, Some(previous)));
        }
        let window = self.windows_call(ctx, |call| {
            call.place(windows::Place {
                origin,
                ask,
                place: place.into(),
                content_lines: lines,
                retain: true,
            })
        })?;
        Ok((window, None))
    }

    fn relist_directory(
        &self,
        mut ctx: &dyn Calls,
        stay: &Stay,
        dir: Rd,
        source: Rd,
        origin: Rd,
    ) -> Result<(), Error> {
        use reovim_client_api::draft;
        let listed = self.listing_call(ctx, |c| {
            c.relist(directory::Relist { source, directory: dir })
        })?;
        draft::Call(&mut ctx, stay.h).reload()?;
        let title = ops::info(ctx, dir)?.name.unwrap_or_else(|| "/".into());
        self.windows_call(ctx, |c| {
            c.refresh(windows::Refresh {
                window: stay.window,
                origin,
                title,
                content_lines: listed.lines,
            })
        })?;
        let mut listings = self.directories.visible.borrow_mut();
        let old = listings.get_mut(&stay.draft).ok_or(Error::Gone)?;
        old.directory = dir;
        old.spans = listed.spans;
        Ok(())
    }

    pub(super) fn directory_unshown(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
    ) -> Result<(), Error> {
        let mut listings = self.directories.visible.borrow_mut();
        let Some(listing) = listings.get_mut(&draft) else { return Ok(()) };
        let stays = self.stays.borrow();
        if stays.get(&listing.window).is_none_or(|s| s.draft != draft) {
            listing.window = NONE;
        }
        if stays.values().any(|s| s.draft == draft) {
            return Ok(());
        }
        let old = listings.remove(&draft).ok_or(Error::Gone)?;
        drop(listings);
        drop(stays);
        self.retire_listing(ctx, draft, old.source)
    }

    fn retire_listing(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
        source: Rd,
    ) -> Result<(), Error> {
        self.retire_owned_draft(ctx, draft, source)?;
        self.listing_call(ctx, |c| c.release(source))
    }

    pub(super) fn directory_spans(&self, view: &mut window::View) {
        if let Some(listing) = self.directories.visible.borrow().get(&view.over)
        {
            view.spans.extend_from_slice(&listing.spans);
        }
    }

    pub(super) fn owns_directory_draft(&self, draft: Rd) -> bool {
        self.directories.visible.borrow().contains_key(&draft)
    }

    pub(super) fn current_directory(&self) -> Option<Rd> {
        self.active_listing(|s| s.directory)
    }

    fn tab_listing<T>(
        &self,
        tab: Rd,
        get: impl FnOnce(&Listing) -> T,
    ) -> Option<T> {
        self.directories
            .visible
            .borrow()
            .values()
            .find(|s| s.tab == tab && s.window != NONE)
            .map(get)
    }

    fn active_listing<T>(&self, get: impl FnOnce(&Listing) -> T) -> Option<T> {
        if self.directories.visible.borrow().is_empty() {
            return None;
        }
        let stay = self.stay().ok()?;
        self.directories
            .visible
            .borrow()
            .get(&stay.draft)
            .filter(|s| s.window == stay.window)
            .map(get)
    }
}

fn read_current(
    call: &mut windows::Call<'_, &dyn Calls>,
) -> Result<windows::Current, Error> {
    call.current()
}
