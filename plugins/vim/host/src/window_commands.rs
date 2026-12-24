//! Vim window intents over the public Client manager.

use alloc::collections::BTreeSet;
use alloc::vec::Vec;
use reovim_client_api::windows::{FULL, tabs, windows};
use reovim_kernel_interface::{Calls, Error, Rd, Rights};
use reovim_plugin_vim::window_command::WindowCommand;
use reovim_plugin_vim::{Mode, Quit};
use reovim_sdk::{cell, decode, ops, walk::ROOT};

use crate::Editor;

const TOOL_WINDOW: &str = "Not available in a tool window";

impl Editor {
    pub(super) fn window_command(
        &self,
        ctx: &dyn Calls,
        command: &WindowCommand,
    ) -> Result<(), Error> {
        let result = self.windows_call(ctx, |call| {
            self.window_operation(ctx, call, command)
        });
        if matches!(command, WindowCommand::Swap { .. })
            && result == Err(Error::Denied)
        {
            self.fails(TOOL_WINDOW);
            return Ok(());
        }
        self.window_result(result, ())
    }

    pub(super) fn close_split(
        &self,
        ctx: &dyn Calls,
        force: bool,
    ) -> Result<bool, Error> {
        let stay = self.stay()?;
        let discard =
            force && stay.mounted.get().is_none() && self.unsaved(ctx)?;
        let result = self
            .windows_call(ctx, |call| close_if_split(self, force, ctx, call));
        if discard && result == Ok(true) {
            self.abandon(ctx, stay.draft)?;
        }
        // A refused close must consume :quit without exiting the editor.
        self.window_result(result, true)
    }

    pub(super) fn discard_on_close(
        &self,
        ctx: &dyn Calls,
        index: usize,
    ) -> Result<bool, Error> {
        let target = self.windows_call(ctx, |call| {
            let split = !tool_window(call)?
                && (ordered(ctx, call)?.len() > 1 || multiple_tabs(ctx)?);
            split.then(|| indexed(ctx, call, index)).transpose()
        })?;
        target.map_or(Ok(false), |rd| self.discard_last_view(ctx, rd))
    }

    pub(super) fn last_mounted_window(&self, stay: &crate::Stay) -> bool {
        stay.mounted.get().is_some()
            && !self.stays.borrow().values().any(|other| {
                other.window != stay.window && other.draft == stay.draft
            })
    }

    fn discard_last_view(
        &self,
        ctx: &dyn Calls,
        window: Rd,
    ) -> Result<bool, Error> {
        let stay =
            self.stays.borrow().get(&window).cloned().ok_or(Error::Gone)?;
        if !self.last_mounted_window(&stay)
            || !self.unsaved_draft(ctx, stay.draft)?
        {
            return Ok(false);
        }
        if self.discard_busy(ctx, stay.draft)? {
            return Ok(true);
        }
        self.discard_file(ctx, stay.draft)?;
        Ok(false)
    }

    pub(super) fn window_result<T>(
        &self,
        result: Result<T, Error>,
        refused: T,
    ) -> Result<T, Error> {
        if matches!(result, Err(Error::Busy)) {
            self.fails("E565: Not allowed to change text or change window");
            return Ok(refused);
        }
        result
    }

    pub(super) fn windows_call<T, F>(
        &self,
        ctx: &dyn Calls,
        run: F,
    ) -> Result<T, Error>
    where
        F: FnOnce(&mut windows::Call<'_, &dyn Calls>) -> Result<T, Error>,
    {
        let manager = cell::resolve(ctx, ROOT, "/self/dev/windows")?;
        let h = ctx.open(manager, Rights::WRITE.union(Rights::READ))?;
        let mut caller = ctx;
        let mut call = windows::Call(&mut caller, h);
        let result = (|| {
            let before = call.current()?;
            let result = run(&mut call);
            let after = call.current()?;
            self.window_changed.set(
                self.window_changed.get() || before.revision != after.revision,
            );
            result
        })();
        ops::close(ctx, h)?;
        result
    }

    fn window_operation(
        &self,
        ctx: &dyn Calls,
        call: &mut windows::Call<'_, &dyn Calls>,
        command: &WindowCommand,
    ) -> Result<(), Error> {
        if !matches!(
            command,
            WindowCommand::Focus { .. } | WindowCommand::Cycle { .. }
        ) && tool_window(call)?
        {
            return self.tool_command(call, command);
        }
        match command {
            WindowCommand::Split { axis, size, before } => {
                let ask = crate::open::Ask {
                    target: crate::NONE,
                    plugin: alloc::string::String::new(),
                    name: alloc::string::String::new(),
                    line: 0,
                    locator: alloc::string::String::new(),
                };
                let result = call.split(windows::Split {
                    window: crate::NONE,
                    ask,
                    axis: *axis,
                    before: *before,
                    size: u64::try_from(*size).unwrap_or(u64::MAX),
                });
                self.window_split_result(result)
            }
            WindowCommand::Open { axis, size, path } => {
                self.window_open(ctx, call, *axis, *size, path)
            }
            WindowCommand::Close { index, quit } => {
                self.window_close(ctx, call, *index, *quit)
            }
            WindowCommand::Only(index) => {
                let window = indexed(ctx, call, *index)?;
                call.only(window)
            }
            WindowCommand::Cycle { backward, index } => {
                cycle(ctx, call, *backward, *index)
            }
            WindowCommand::Focus { direction, count } => {
                self.window_focus(ctx, call, direction, *count)
            }
            WindowCommand::Swap { direction } => call.swap(windows::Focus {
                window: crate::NONE,
                direction: (*direction).into(),
            }),
            WindowCommand::MaximizeOrEqualize => toggle_fit(call),
            WindowCommand::Resize { axis, amount } => {
                call.resize(resized(*axis, *amount))
            }
            WindowCommand::Fit { axis, size } => call.fit(windows::Fit {
                window: crate::NONE,
                axis: *axis,
                size: u64::try_from(*size).unwrap_or(u64::MAX),
            }),
            WindowCommand::Equalize => call.equalize(crate::NONE),
        }
    }

    fn tool_command(
        &self,
        call: &mut windows::Call<'_, &dyn Calls>,
        command: &WindowCommand,
    ) -> Result<(), Error> {
        if matches!(command, WindowCommand::Close { index: 0, .. })
            || matches!(command, WindowCommand::Close { .. })
                && self.current_directory().is_some()
        {
            return call.close(crate::NONE);
        }
        self.fails(TOOL_WINDOW);
        Ok(())
    }

    fn window_focus(
        &self,
        ctx: &dyn Calls,
        call: &mut windows::Call<'_, &dyn Calls>,
        direction: &str,
        count: usize,
    ) -> Result<(), Error> {
        let inserting = self.vim.borrow().mode() == Mode::Insert;
        let origin = self.stay()?.window;
        focus_many(ctx, call, direction, count)?;
        if inserting && self.stay()?.window != origin {
            self.vim.borrow_mut().resume_window_insert();
        }
        Ok(())
    }

    fn window_split_result(
        &self,
        result: Result<Rd, Error>,
    ) -> Result<(), Error> {
        match result {
            Ok(_) => Ok(()),
            Err(Error::Busy) => {
                self.fails("E36: Not enough room");
                Ok(())
            }
            Err(Error::NoSpace) => {
                self.fails(&alloc::format!("E: {FULL}"));
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    fn window_close(
        &self,
        ctx: &dyn Calls,
        call: &mut windows::Call<'_, &dyn Calls>,
        index: usize,
        quit: bool,
    ) -> Result<(), Error> {
        let all = ordered(ctx, call)?;
        if all.len() > 1 || multiple_tabs(ctx)? {
            let current = call.current()?.window;
            let window = indexed_in(current, &all, index)?;
            return call.close(window);
        }
        if quit {
            self.quit(ctx, Quit::Ask)
        } else {
            self.fails("E444: Cannot close last window");
            Ok(())
        }
    }
}

fn toggle_fit(call: &mut windows::Call<'_, &dyn Calls>) -> Result<(), Error> {
    let current = call.current()?;
    call.fit(windows::Fit { window: current.window, axis: 0, size: 0 })?;
    // Geometry returns only changed weights. At maximum, Fit keeps revision.
    if call.current()?.revision == current.revision {
        call.equalize(current.tab)?;
    }
    Ok(())
}

fn tool_window(
    call: &mut windows::Call<'_, &dyn Calls>,
) -> Result<bool, Error> {
    let current = call.inspect(crate::NONE)?;
    Ok(current.floating || !current.place.is_empty())
}

fn indexed(
    ctx: &dyn Calls,
    call: &mut windows::Call<'_, &dyn Calls>,
    index: usize,
) -> Result<Rd, Error> {
    let current = call.current()?.window;
    if index == 0 {
        return Ok(current);
    }
    indexed_in(current, &ordered(ctx, call)?, index)
}

fn indexed_in(current: Rd, all: &[Rd], index: usize) -> Result<Rd, Error> {
    if index == 0 {
        return Ok(current);
    }
    all.get(index.saturating_sub(1).min(all.len().saturating_sub(1)))
        .copied()
        .ok_or(Error::Gone)
}

pub fn ordered(
    ctx: &dyn Calls,
    call: &mut windows::Call<'_, &dyn Calls>,
) -> Result<Vec<Rd>, Error> {
    let current = call.current()?;
    let tab: tabs::Tab = decode(&ops::bytes(ctx, current.tab)?)?;
    if tab.revision != current.revision {
        return Err(Error::Stale);
    }
    let mut pending = alloc::vec![tab.root];
    let mut seen = BTreeSet::new();
    let mut windows = Vec::new();
    while let Some(rd) = pending.pop() {
        if !seen.insert(rd) {
            return Err(Error::Invalid);
        }
        let node = call.node(rd)?;
        if node.revision != current.revision {
            return Err(Error::Stale);
        }
        match node.axis {
            0 => windows.push(node.window),
            1 | 2 => pending.extend([node.second, node.first]),
            _ => return Err(Error::Invalid),
        }
    }
    Ok(windows)
}

fn focus_many(
    ctx: &dyn Calls,
    call: &mut windows::Call<'_, &dyn Calls>,
    direction: &str,
    count: usize,
) -> Result<(), Error> {
    let limit = ordered(ctx, call)?.len();
    let mut before = call.current()?.window;
    for _ in 0..count.max(1).min(limit) {
        let after = call.focus(windows::Focus {
            window: crate::NONE,
            direction: direction.into(),
        })?;
        if before == after {
            break;
        }
        before = after;
    }
    Ok(())
}

impl Editor {
    fn window_open(
        &self,
        ctx: &dyn Calls,
        call: &mut windows::Call<'_, &dyn Calls>,
        axis: u8,
        size: usize,
        path: &str,
    ) -> Result<(), Error> {
        let Some((ask, fresh)) = self.window_target(ctx, path)? else {
            return Ok(());
        };
        let result = call.split(windows::Split {
            window: crate::NONE,
            ask,
            axis,
            before: true,
            size: u64::try_from(size).unwrap_or(u64::MAX),
        });
        if result.is_err()
            && let Some(draft) = fresh
        {
            self.close_draft(ctx, draft)?;
        }
        self.window_split_result(result)
    }

    pub(super) fn window_target(
        &self,
        ctx: &dyn Calls,
        path: &str,
    ) -> Result<Option<(crate::open::Ask, Option<Rd>)>, Error> {
        use alloc::string::String;
        let mut ask = crate::open::Ask {
            target: crate::NONE,
            plugin: String::new(),
            name: String::new(),
            line: 0,
            locator: String::new(),
        };
        if path.is_empty() {
            return self.fresh_buffer(ctx, ask).map(Some);
        }
        if path == "#" {
            return self.window_alternate(ctx, ask);
        }
        let Some((target, locator)) = self.window_path(ctx, path)? else {
            return self.window_missing(ctx, path, ask);
        };
        let apis = ops::info(ctx, target)?.apis;
        let directory = !apis.contains(&reovim_text_api::text::hash())
            && reovim_text_api::lists(ctx, target)?;
        if directory && !crate::buffer_list::own_unsaved(ctx, target)? {
            self.fails(&alloc::format!("E17: \"{path}\" is a directory"));
            return Ok(None);
        }
        if !directory && self.no_text(ctx, target)? {
            return Ok(None);
        }
        ask.plugin = if directory { "vim".into() } else { ask.plugin };
        ask.target = target;
        ask.locator = locator.into();
        Ok(Some((ask, None)))
    }
    fn window_missing(
        &self,
        ctx: &dyn Calls,
        path: &str,
        mut ask: crate::open::Ask,
    ) -> Result<Option<(crate::open::Ask, Option<Rd>)>, Error> {
        let Some(name) = self.new_name(ctx, path)? else {
            self.fails(&alloc::format!("E345: Can't find file {path}"));
            return Ok(None);
        };
        ask.name = name;
        self.fresh_buffer(ctx, ask).map(Some)
    }

    fn window_alternate(
        &self,
        ctx: &dyn Calls,
        mut ask: crate::open::Ask,
    ) -> Result<Option<(crate::open::Ask, Option<Rd>)>, Error> {
        let alternate = self.vim.borrow().alternate();
        let Some(target) = alternate else {
            self.fails("E23: No alternate file");
            return Ok(None);
        };
        let list = self.listed(ctx)?;
        let item = list.iter().find(|item| item.source == target);
        ask.plugin = crate::buffer_list::kept_plugin(ctx, item, None)?.into();
        ask.target = target;
        Ok(Some((ask, None)))
    }

    fn window_path<'a>(
        &self,
        ctx: &dyn Calls,
        path: &'a str,
    ) -> Result<Option<(Rd, &'a str)>, Error> {
        let (from, rest) = self.from(path);
        match cell::resolve(ctx, from, rest) {
            Ok(target) => return Ok(Some((target, ""))),
            Err(Error::Gone) => {}
            Err(error) => return Err(error),
        }
        let (path, Some(locator)) = reovim_sdk::path::split(path) else {
            return Ok(None);
        };
        let (from, rest) = self.from(path);
        match cell::resolve(ctx, from, rest) {
            Ok(target) => Ok(Some((target, locator))),
            Err(Error::Gone) => Ok(None),
            Err(error) => Err(error),
        }
    }
}

impl Editor {
    fn fresh_buffer(
        &self,
        ctx: &dyn Calls,
        mut ask: crate::open::Ask,
    ) -> Result<(crate::open::Ask, Option<Rd>), Error> {
        let draft = self.create_draft(ctx, &ask.name)?;
        ask.target = draft;
        Ok((ask, Some(draft)))
    }

    pub(super) fn close_draft(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
    ) -> Result<(), Error> {
        let list = cell::resolve(ctx, ROOT, "/self/dev/buffers")?;
        let h = ctx.open(list, Rights::WRITE)?;
        let mut caller = ctx;
        let result =
            reovim_client_api::buffers::Call(&mut caller, h).close(draft);
        ops::close(ctx, h)?;
        if crate::closed_draft(result).is_ok() {
            self.draft_names.borrow_mut().remove(&draft);
            self.file_names.borrow_mut().remove(&draft);
            self.seen(draft);
            self.not_left(draft);
        }
        result
    }
}

pub fn displayed_window(
    ctx: &dyn Calls,
    call: &mut windows::Call<'_, &dyn Calls>,
    draft: Rd,
) -> Result<Option<(Rd, Rd)>, Error> {
    let root = cell::resolve(ctx, ROOT, "/self/dev/windows")?;
    for window in ops::children(ctx, root)? {
        let info = call.inspect(window)?;
        if info.over == draft {
            return Ok(Some((window, info.tab)));
        }
    }
    Ok(None)
}

fn cycle(
    ctx: &dyn Calls,
    call: &mut windows::Call<'_, &dyn Calls>,
    backward: bool,
    index: usize,
) -> Result<(), Error> {
    let direction = if backward { "previous" } else { "next" };
    let (window, direction) = if index == 0 {
        (crate::NONE, direction)
    } else {
        (indexed(ctx, call, index)?, "")
    };
    call.focus(windows::Focus { window, direction: direction.into() }).map(drop)
}

const fn resized(axis: u8, amount: i64) -> windows::Resize {
    windows::Resize {
        window: crate::NONE,
        cols: if axis == 1 { amount } else { 0 },
        rows: if axis == 2 { amount } else { 0 },
    }
}

fn close_if_split(
    editor: &Editor,
    force: bool,
    ctx: &dyn Calls,
    call: &mut windows::Call<'_, &dyn Calls>,
) -> Result<bool, Error> {
    if last_window(ctx, call)? {
        return Ok(false);
    }
    if force && editor.discard_last_view(ctx, call.current()?.window)? {
        return Ok(true);
    }
    let current = call.current()?.window;
    call.close(current)?;
    Ok(true)
}

pub fn last_window(
    ctx: &dyn Calls,
    call: &mut windows::Call<'_, &dyn Calls>,
) -> Result<bool, Error> {
    Ok(!tool_window(call)?
        && ordered(ctx, call)?.len() == 1
        && !multiple_tabs(ctx)?)
}

fn multiple_tabs(ctx: &dyn Calls) -> Result<bool, Error> {
    let tabs = cell::resolve(ctx, ROOT, "/self/dev/tabs")?;
    Ok(ops::children(ctx, tabs)?.len() > 1)
}
