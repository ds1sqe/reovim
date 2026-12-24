//! Composition-owned window attachment and input handover.

use super::{
    Calls, Cells, DRIVER, Editor, Error, Flags, Mode, NONE, PreparedStay, ROOT,
    Rc, Rd, Rights, Stay, cell, decode, format, ops, regions, registered,
};
use reovim_client_api::windows::{command_line, window_owner};
use reovim_kernel_interface::Kind;

use crate::reload::Place;

const WINDOW_WRITE: &str = "Window switch refused during write";

impl Editor {
    pub(super) fn window_api(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        api: reovim_kernel_interface::Hash,
        n: u16,
        input: &[u8],
    ) -> Option<Result<alloc::vec::Vec<u8>, Error>> {
        if api == window_owner::hash() {
            return Some(window_owner::dispatch(self, ctx, rd, n, input));
        }
        (api == command_line::hash())
            .then(|| command_line::dispatch(self, ctx, rd, n, input))
    }

    pub(super) fn start_windows(
        &self,
        ctx: &dyn Calls,
        home: Rd,
    ) -> Result<(), Error> {
        let env = ctx.register(DRIVER, home, Some("env"))?;
        ctx.report(
            env,
            Flags::READ.union(Flags::WRITE),
            &[reovim_sdk::env::env::decl()],
        )?;
        let windows = ctx.register(DRIVER, home, Some("windows"))?;
        ctx.report(
            windows,
            Flags::READ.union(Flags::WRITE).union(Flags::CONTAINER),
            &[window_owner::decl(), command_line::decl()],
        )?;
        let view = ctx.register(DRIVER, home, Some("view"))?;
        ctx.report(view, Flags::READ, &[])?;
        let cells = registered(ctx, home, view, false)?;
        cells.bin.publish(ctx, &self.commands, "")?;
        self.legacy.replace(Some(Rc::new(cells)));
        self.messages.borrow().start(ctx, home)?;
        self.home.set(Some(home));
        self.window_owner.set(Some(windows));
        let pointer = cell::resolve(ctx, ROOT, "/self/dev/input/pointer")?;
        self.pointer.set(Some(ctx.open(pointer, Rights::READ)?));
        Ok(())
    }

    pub(super) fn publish_legacy(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let Some(cells) = self.legacy.borrow().clone() else { return Ok(()) };
        let stay = self.stay()?;
        let ids = [
            cells.mode,
            cells.kind,
            cells.pending,
            cells.recording,
            cells.search,
            cells.searching,
            cells.saving,
            cells.keymap,
        ];
        let mut options_changed = false;
        for rd in ids.into_iter().chain(
            cells
                .options
                .iter()
                .filter(|(_, s)| !s.client_owned())
                .map(|(rd, _)| *rd),
        ) {
            options_changed |= self.legacy_fact(ctx, &stay, &cells, rd)?
                && cells.options.contains_key(&rd);
        }
        if options_changed {
            ctx.changed(cells.options_root, Kind::Modify)?;
        }
        Ok(())
    }

    fn legacy_fact(
        &self,
        ctx: &dyn Calls,
        stay: &Stay,
        cells: &Cells,
        rd: Rd,
    ) -> Result<bool, Error> {
        let Some(bytes) = self.held_cells(ctx, stay, cells, rd) else {
            return Ok(false);
        };
        let mut facts = self.legacy_facts.borrow_mut();
        if facts.get(&rd) == Some(&bytes) {
            return Ok(false);
        }
        facts.insert(rd, bytes);
        drop(facts);
        ctx.changed(rd, Kind::Modify)?;
        Ok(true)
    }

    pub(super) fn window_kind(&self, stay: &Stay) -> &'static str {
        if self.owns_directory_draft(stay.draft) {
            "directory\n"
        } else if self.output_draft(stay.draft) {
            "output\n"
        } else if self.repl_buffer(stay.draft) {
            "repl\n"
        } else {
            "text\n"
        }
    }

    fn context_home(&self, ctx: &dyn Calls) -> Result<Rd, Error> {
        let owner = self.window_owner.get().ok_or(Error::Closed)?;
        let home = ctx.register(DRIVER, owner, None)?;
        ctx.name(home, Some(&format!("{}", home.0)))?;
        ctx.report(home, Flags::CONTAINER, &[])?;
        Ok(home)
    }

    pub(super) fn active_context(
        &self,
        ctx: &dyn Calls,
        stay: &Stay,
    ) -> Result<bool, Error> {
        use reovim_client_api::windows::windows;
        if self.stay()?.window != stay.window {
            return Ok(false);
        }
        let manager = cell::resolve(ctx, ROOT, "/self/dev/windows")?;
        let h = ctx.open(manager, Rights::READ)?;
        let mut calls = ctx;
        let current = windows::Call(&mut calls, h).current();
        ops::close(ctx, h)?;
        if current?.window != stay.window {
            return Ok(false);
        }
        let context = cell::resolve(ctx, stay.window, "context")?;
        let context: regions::Context = decode(&ops::bytes(ctx, context)?)?;
        Ok(context.mode == stay.cells.mode)
    }

    fn activate_prepared(
        &self,
        ctx: &dyn Calls,
        window: Rd,
        target: &Rc<Stay>,
        old: &Rc<Stay>,
        prepared: crate::paging::FocusPage,
    ) -> Result<(), Error> {
        prepared.validate(ctx, target.draft, target.h)?;
        let current =
            self.stays.borrow().get(&window).cloned().ok_or(Error::Gone)?;
        if !Rc::ptr_eq(target, &current) || !Rc::ptr_eq(old, &self.stay()?) {
            return Err(Error::Stale);
        }
        self.vim.borrow_mut().activate_page(window, prepared.page)?;
        self.pair_clear(ctx);
        Ok(())
    }

    pub(super) fn read_context(
        &self,
        rd: Rd,
    ) -> Result<(Rc<Stay>, Rc<Cells>), Error> {
        let stays = self.stays.borrow();
        if let Some(stay) = stays.values().find(|stay| stay.cells.owns(rd)) {
            return Ok((stay.clone(), stay.cells.clone()));
        }
        drop(stays);
        let stay = self.stay()?;
        let cells = self.legacy.borrow().clone().ok_or(Error::Closed)?;
        Ok((stay, cells))
    }
}

impl window_owner::Api for Editor {
    fn attach(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        request: window_owner::Attach,
    ) -> Result<Rd, Error> {
        if self.stays.borrow().contains_key(&request.window) {
            return Err(Error::Busy);
        }
        let home = self.context_home(ctx)?;
        let result = self.attach_prepared(ctx, home, &request);
        if result.is_err() {
            ctx.unregister(home)?;
            return result;
        }
        name_context(ctx, home, request.window)?;
        result
    }

    fn detach(&self, ctx: &dyn Calls, _: Rd, window: Rd) -> Result<(), Error> {
        self.prepare_window_change(ctx, window, WINDOW_WRITE)?;
        let stay =
            self.stays.borrow().get(&window).cloned().ok_or(Error::Gone)?;
        let next = self
            .stays
            .borrow()
            .values()
            .find(|stay| stay.window != window)
            .cloned();
        if self.stay().is_ok_and(|active| active.window == window) {
            self.detach_active(ctx, next)?;
        }
        if self.discard_detached.get() && self.last_mounted_window(&stay) {
            self.discard_modified(ctx, stay.draft)?;
        }
        self.vim.borrow_mut().close_window(window)?;
        self.stays.borrow_mut().remove(&window);
        self.unseen(stay.draft);
        let restore = self.restore_origin_preview(ctx, window);
        // Finish the last mounted view while detach can report a failed
        // refresh. The lease close callback cannot return an error.
        let mounted = if stay.mounted.get().is_some() {
            self.mount_closed(ctx)
        } else {
            Ok(())
        };
        let discarded = Self::discard_stay(ctx, &stay);
        let transcript = self.repl_unshown(ctx);
        self.directory_unshown(ctx, stay.draft)?;
        let output = self.output_unshown(ctx, window, stay.draft);
        restore.and(mounted).and(discarded).and(transcript).and(output)
    }

    fn activate(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        window: Rd,
    ) -> Result<(), Error> {
        self.settle_input(ctx, crate::BindingTurn::Handover)?;
        let target =
            self.stays.borrow().get(&window).cloned().ok_or(Error::Gone)?;
        self.check_window_write(WINDOW_WRITE)?;
        if self.vim.borrow().mode() == Mode::Command {
            return Err(Error::Busy);
        }
        let old = self.stay()?;
        let tool_asked = old.asked.get()
            && self.windows_call(ctx, |c| {
                Ok(!c.inspect(old.window)?.place.is_empty())
            })?;
        let want = self.vim.borrow().window_page_wanted(window)?;
        let prepared = if let Some(want) = want {
            self.sent_or_kept(ctx, Place::Other)?;
            let height = target.surface.region()?.size(ctx)?.rows;
            Some(crate::paging::prepare_focus(
                ctx,
                target.draft,
                target.h,
                crate::count(height),
                &want,
            )?)
        } else {
            None
        };
        if prepared.is_none() {
            self.pair_clear(ctx);
        }
        // Normal paged input stays captured until the prepared page is fenced.
        if prepared.is_none() || self.vim.borrow().mode() != Mode::Normal {
            let effect = self.vim.borrow_mut().finish_window();
            self.act(ctx, effect)?;
        }
        self.sent_or_kept(ctx, Place::Other)?;
        if let Some(prepared) = prepared {
            self.activate_prepared(ctx, window, &target, &old, prepared)?;
        } else {
            self.vim.borrow_mut().activate_window(window)?;
        }
        self.handover_inputs()?;
        // A tool can open a file in another window and stay attached.
        if tool_asked {
            old.asked.set(false);
            old.leaving.set(false);
        }
        // Refresh after the window manager finishes its focus change.
        self.directories.entered.set(self.owns_directory_draft(target.draft));
        self.stay.replace(Some(target));
        self.publish_fact(ctx, &old, old.cells.mode)?;
        self.publish_fact(ctx, &old, old.cells.pending)?;
        self.publish_facts(ctx)?;
        self.reset_insert_resolver();
        Ok(())
    }

    fn show(&self, ctx: &dyn Calls, _: Rd, window: Rd) -> Result<Rd, Error> {
        self.prepare_window_change(ctx, window, super::E788)?;
        let old =
            self.stays.borrow().get(&window).cloned().ok_or(Error::Gone)?;
        let tool = old.tool_after_dismiss.take();
        let discard = old.discard_on_show.take();
        let home = self.context_home(ctx)?;
        let active = self.stay()?.window == window;
        let place = if active { Place::Active } else { Place::Other };
        let prepared = match self.prepare_stay(ctx, home, window, None, place) {
            Ok(prepared) => prepared,
            Err(error) => {
                old.asked.set(false);
                old.leaving.set(false);
                ctx.unregister(home)?;
                return Err(error);
            }
        };
        let stay = prepared.stay.clone();
        if let Err(error) = self.looks_for(ctx, stay.draft) {
            Self::discard_stay(ctx, &stay)?;
            return Err(error);
        }
        let view = stay.cells.view;
        let prose = prepared.prose;
        let result = if active {
            self.rebind_active(ctx, prepared, &old)
        } else {
            self.greet_beside();
            self.rebind_passive(&prepared)
        };
        if let Err(error) = result {
            old.asked.set(false);
            old.leaving.set(false);
            Self::discard_stay(ctx, &stay)?;
            return Err(error);
        }
        self.stays.borrow_mut().insert(stay.window, stay.clone());
        self.unseen(old.draft);
        self.retire_replaced(ctx, &old, stay.draft, discard)?;
        name_context(ctx, home, window)?;
        self.directory_unshown(ctx, old.draft)?;
        self.output_unshown(ctx, window, old.draft)?;
        // Dismissing an options preview can restore the session defaults.
        self.vim.borrow_mut().window_prose(window, prose)?;
        self.repl_unshown(ctx)?;
        if active
            && let Some((draft, ask)) = tool
            && stay.draft == draft
        {
            // Back from the tool now returns to the restored file.
            self.request_show(ctx, &stay, ask)?;
        }
        Ok(view)
    }

    fn check_detach(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        request: window_owner::Check,
    ) -> Result<(), Error> {
        let window = request.window;
        let stay =
            self.stays.borrow().get(&window).cloned().ok_or(Error::Gone)?;
        let discards = self.discard_detached.get();
        if discards
            && stay.mounted.get().is_some()
            && self.discard_busy(ctx, stay.draft)?
        {
            return Err(Error::Busy);
        }
        let active = self.stay().is_ok_and(|stay| stay.window == window);
        if active && self.save_awaited() {
            return Err(Error::Busy);
        }
        if discards {
            return Ok(());
        }
        self.keeps_view(ctx, &stay, (active, request.first))
    }
}

impl Editor {
    fn prepare_window_change(
        &self,
        ctx: &dyn Calls,
        window: Rd,
        refusal: &'static str,
    ) -> Result<(), Error> {
        if self.stay().is_ok_and(|active| active.window == window) {
            self.settle_input(ctx, crate::BindingTurn::Handover)?;
            self.check_window_write(refusal)?;
        }
        Ok(())
    }

    fn attach_prepared(
        &self,
        ctx: &dyn Calls,
        home: Rd,
        request: &window_owner::Attach,
    ) -> Result<Rd, Error> {
        let first = self.stays.borrow().is_empty();
        let origin = (request.origin != NONE).then_some(request.origin);
        let prepared =
            self.prepare_stay(ctx, home, request.window, origin, Place::New)?;
        let prose = prepared.prose;
        let stay = prepared.stay.clone();
        let view = stay.cells.view;
        if first {
            self.install_stay(ctx, prepared)?;
        } else if let Err(error) =
            self.looks_for(ctx, stay.draft).and_then(|()| {
                self.greet_beside();
                let start = passive_start(&prepared, origin);
                self.vim.borrow_mut().prepare_window(start)
            })
        {
            Self::discard_stay(ctx, &stay)?;
            return Err(error);
        }
        self.vim.borrow_mut().window_prose(stay.window, prose)?;
        self.stays.borrow_mut().insert(stay.window, stay);
        Ok(view)
    }

    fn rebind_active(
        &self,
        ctx: &dyn Calls,
        prepared: PreparedStay,
        old: &Rc<Stay>,
    ) -> Result<(), Error> {
        let saved = self.vim.borrow().checkpoint_window();
        self.vim.borrow_mut().leave();
        if let Err(error) = self.install_stay(ctx, prepared) {
            self.vim.borrow_mut().restore_window(saved)?;
            self.stay.replace(Some(old.clone()));
            return Err(error);
        }
        self.queue.borrow_mut().retain(|input| input.origin != super::TYPED);
        old.keyboard_pending.set(0);
        Ok(())
    }

    /// The greeting of a window beside the active one, said at once: only
    /// an active window says its own when it is installed.
    fn greet_beside(&self) {
        if let Some(greeting) = self.greeting.borrow_mut().take() {
            self.says(&greeting);
        }
    }

    fn rebind_passive(&self, prepared: &PreparedStay) -> Result<(), Error> {
        self.vim.borrow_mut().rebind_window(passive_start(prepared, None))
    }

    fn detach_active(
        &self,
        ctx: &dyn Calls,
        next: Option<Rc<Stay>>,
    ) -> Result<(), Error> {
        if let Some(next) = next {
            return window_owner::Api::activate(self, ctx, NONE, next.window);
        }
        let effect = self.vim.borrow_mut().finish_window();
        self.act(ctx, effect)?;
        self.sent_or_kept(ctx, Place::Other)?;
        self.stay.borrow_mut().take();
        Ok(())
    }

    pub(super) fn discard_stay(
        ctx: &dyn Calls,
        stay: &Stay,
    ) -> Result<(), Error> {
        let mut result = stay.surface.close(ctx);
        if let Some(sought) = stay.sought.borrow_mut().take() {
            let matches = ops::close(ctx, sought.matches);
            let held = ops::close(ctx, sought.held);
            result = result.and(matches).and(held);
        }
        let closed = ops::close(ctx, stay.h);
        let lease = stay.mounted.take().map_or(Ok(()), |h| ops::close(ctx, h));
        let removed = ctx.unregister(stay.home);
        result.and(closed).and(lease).and(removed)
    }

    fn retire_replaced(
        &self,
        ctx: &dyn Calls,
        old: &Stay,
        new: Rd,
        action: Option<super::Discard>,
    ) -> Result<(), Error> {
        let discard = match action {
            Some(super::Discard::Follow(target)) => {
                target == new
                    && (old.mounted.get().is_none()
                        || self.installing() != Some(old.draft))
            }
            Some(super::Discard::Delete | super::Discard::Source(_)) => true,
            None => {
                self.discard_detached.get() && self.last_mounted_window(old)
            }
        };
        let mounted = old.mounted.get().is_some();
        // The final lease refreshes the original and closes the view.
        if mounted && discard {
            self.discard_modified(ctx, old.draft)?;
        }
        self.retire_stay(ctx, old);
        if let Some(super::Discard::Source(original)) = action {
            return self.retire_source(ctx, original);
        }
        if discard
            && !mounted
            && let Err(error) = self.abandon(ctx, old.draft)
        {
            self.fails(&format!("abandon draft: {error:?}"));
        }
        Ok(())
    }

    fn retire_stay(&self, ctx: &dyn Calls, stay: &Stay) {
        if let Err(error) = Self::discard_stay(ctx, stay) {
            self.fails(&format!("window context close: {error:?}"));
        }
    }
}

/// Give a context the name its window has under `dev/windows`. The one
/// it replaces holds that name until it is retired.
fn name_context(ctx: &dyn Calls, home: Rd, window: Rd) -> Result<(), Error> {
    ctx.name(home, ops::info(ctx, window)?.name.as_deref())
}

fn passive_start(
    prepared: &PreparedStay,
    origin: Option<Rd>,
) -> reovim_plugin_vim::windows::WindowStart<'_> {
    reovim_plugin_vim::windows::WindowStart {
        window: prepared.stay.window,
        origin,
        buffer: prepared.stay.draft,
        source: prepared.source,
        bytes: &prepared.bytes,
        rows: prepared.rows,
        line: prepared.ask.line,
    }
}

impl Cells {
    fn owns(&self, rd: Rd) -> bool {
        if self.snapshot == Some(rd) {
            return true;
        }
        [
            self.view,
            self.over,
            self.mode,
            self.kind,
            self.pending,
            self.saving,
            self.marks,
            self.jumps,
            self.recording,
            self.options_root,
            self.folds,
            self.keymap,
            self.point,
            self.search,
            self.searching,
            self.insert,
            self.prompt,
            self.pick,
        ]
        .contains(&rd)
            || self.options.contains_key(&rd)
            || self.registers.contains_key(&rd)
    }
}

impl command_line::Api for Editor {
    fn submit(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        line: command_line::Line,
    ) -> Result<(), Error> {
        let stay = self.stay()?;
        if stay.window != line.window || !self.active_context(ctx, &stay)? {
            return Err(Error::Stale);
        }
        if self.prompt_open.get() || stay.command_line.borrow().is_some() {
            return Err(Error::Busy);
        }
        ctx.changed(stay.cells.view, Kind::Modify)?;
        stay.command_line.replace(Some(line.text));
        Ok(())
    }
}
