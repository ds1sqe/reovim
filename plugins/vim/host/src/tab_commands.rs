//! Vim tab addressing over ordered public Client tab identities.

use alloc::string::String;
use alloc::vec::Vec;
use reovim_client_api::windows::{tabs, windows};
use reovim_kernel_interface::{Calls, Error, Rd, Rights};
use reovim_plugin_vim::tab_command::TabCommand;
use reovim_sdk::{cell, ops, walk::ROOT};

use crate::Editor;

struct Pages {
    order: Vec<Rd>,
    current: usize,
    previous: Option<usize>,
}

impl Editor {
    pub(super) fn tab_command(
        &self,
        ctx: &dyn Calls,
        command: &TabCommand,
    ) -> Result<(), Error> {
        let before = self.windows_call(ctx, read_current)?;
        let manager = cell::resolve(ctx, ROOT, "/self/dev/tabs")?;
        let order = ops::children(ctx, manager)?;
        let current = order
            .iter()
            .position(|tab| *tab == before.tab)
            .ok_or(Error::Gone)?;
        let previous = self
            .previous_tab
            .get()
            .and_then(|tab| order.iter().position(|rd| *rd == tab));
        let pages = Pages { order, current, previous };
        let h = ctx.open(manager, Rights::READ.union(Rights::WRITE))?;
        let mut caller = ctx;
        let result = self.tab_operation(
            ctx,
            &mut tabs::Call(&mut caller, h),
            &pages,
            command,
        );
        ops::close(ctx, h)?;
        let after = self.windows_call(ctx, read_current)?;
        self.remember_tab(&before, &after);
        self.window_result(result, ())
    }

    fn remember_tab(
        &self,
        before: &windows::Current,
        after: &windows::Current,
    ) {
        self.window_changed.set(
            self.window_changed.get() || before.revision != after.revision,
        );
        if before.tab != after.tab {
            self.previous_tab.set(Some(before.tab));
        }
    }

    fn tab_operation(
        &self,
        ctx: &dyn Calls,
        call: &mut tabs::Call<'_, &dyn Calls>,
        pages: &Pages,
        command: &TabCommand,
    ) -> Result<(), Error> {
        match command {
            TabCommand::Cycle { backward, count } => {
                call.select(pages.cycle(*backward, *count))
            }
            TabCommand::New { address, path } => {
                self.new_tab(ctx, call, pages, address, path)
            }
            TabCommand::Close { address, target } => {
                self.close_tab(call, pages, address, target, false)
            }
            TabCommand::Only { address, target } => {
                self.close_tab(call, pages, address, target, true)
            }
            TabCommand::Next { address, count } => {
                self.next_tab(call, pages, address, count)
            }
            TabCommand::Previous { address, count } => {
                self.previous_page(call, pages, address, count)
            }
            TabCommand::Move { address, target } => {
                self.move_tab(call, pages, address, target)
            }
        }
    }

    fn new_tab(
        &self,
        ctx: &dyn Calls,
        call: &mut tabs::Call<'_, &dyn Calls>,
        pages: &Pages,
        address: &str,
        path: &str,
    ) -> Result<(), Error> {
        let Ok(index) = pages.address(address, true) else {
            self.fails("E16: Invalid range");
            return Ok(());
        };
        let home = self.home.get().ok_or(Error::Closed)?;
        let plugin = ops::info(ctx, home)?.name.ok_or(Error::Gone)?;
        let Some((mut ask, fresh)) = self.window_target(ctx, path)? else {
            return Ok(());
        };
        ask.plugin = plugin;
        let place = ask.locator.clone();
        let created = call.create(ask);
        if created.is_err()
            && let Some(draft) = fresh
        {
            self.close_draft(ctx, draft)?;
        }
        let tab = created?;
        self.placed(&place);
        call.r#move(tabs::Move { tab, index: index as u64 })
    }

    fn close_tab(
        &self,
        call: &mut tabs::Call<'_, &dyn Calls>,
        pages: &Pages,
        address: &str,
        target: &str,
        only: bool,
    ) -> Result<(), Error> {
        let Some(text) = self.tab_argument(pages, address, target, false)
        else {
            return Ok(());
        };
        let Some(number) = self.tab_address(pages, text, false) else {
            return Ok(());
        };
        if only {
            return call.only(pages.order[number - 1]);
        }
        if pages.order.len() == 1 {
            self.fails("E784: Cannot close last tab page");
            return Ok(());
        }
        call.close(pages.order[number - 1])
    }

    fn next_tab(
        &self,
        call: &mut tabs::Call<'_, &dyn Calls>,
        pages: &Pages,
        address: &str,
        count: &str,
    ) -> Result<(), Error> {
        let Some(text) = self.tab_argument(pages, address, count, false) else {
            return Ok(());
        };
        if text.is_empty() {
            return call.select(pages.cycle(false, 0));
        }
        let Some(number) = self.tab_address(pages, text, false) else {
            return Ok(());
        };
        call.select(pages.order[number - 1])
    }

    fn previous_page(
        &self,
        call: &mut tabs::Call<'_, &dyn Calls>,
        pages: &Pages,
        address: &str,
        count: &str,
    ) -> Result<(), Error> {
        let Some(text) = self.tab_argument(pages, address, count, false) else {
            return Ok(());
        };
        let count = if text.is_empty() { Ok(1) } else { text.parse::<usize>() };
        let Ok(count) = count else {
            self.fails(&invalid(text));
            return Ok(());
        };
        if count == 0 {
            self.fails(&invalid(text));
            return Ok(());
        }
        call.select(pages.cycle(true, count))
    }

    fn move_tab(
        &self,
        call: &mut tabs::Call<'_, &dyn Calls>,
        pages: &Pages,
        address: &str,
        target: &str,
    ) -> Result<(), Error> {
        let Some(text) = self.tab_argument(pages, address, target, true) else {
            return Ok(());
        };
        if !target.is_empty() && matches!(target, "." | "#") {
            self.fails(&invalid(target));
            return Ok(());
        }
        let index = match pages.destination(text) {
            Ok(index) => index,
            Err(message) => {
                self.fails(&message);
                return Ok(());
            }
        };
        call.r#move(tabs::Move {
            tab: pages.order[pages.current],
            index: index as u64,
        })
    }

    fn tab_address(
        &self,
        pages: &Pages,
        text: &str,
        zero: bool,
    ) -> Option<usize> {
        match pages.address(text, zero) {
            Ok(number) => Some(number),
            Err(message) => {
                self.fails(&message);
                None
            }
        }
    }

    fn tab_argument<'a>(
        &self,
        pages: &Pages,
        address: &'a str,
        tail: &'a str,
        zero: bool,
    ) -> Option<&'a str> {
        if !address.is_empty() && pages.address(address, zero).is_err() {
            self.fails("E16: Invalid range");
            return None;
        }
        Some(if tail.is_empty() { address } else { tail.trim() })
    }
}

impl Pages {
    fn cycle(&self, backward: bool, count: usize) -> Rd {
        let length = self.order.len();
        let index = if backward {
            (self.current + length - count.max(1) % length) % length
        } else if count == 0 {
            (self.current + 1) % length
        } else {
            count
                .checked_sub(1)
                .filter(|index| *index < length)
                .unwrap_or(self.current)
        };
        self.order[index]
    }

    fn address(&self, text: &str, zero: bool) -> Result<usize, String> {
        let number = self.number(text).ok_or_else(|| invalid(text))?;
        let number = usize::try_from(number).map_err(|_| invalid(text))?;
        if number < usize::from(!zero) || number > self.order.len() {
            return Err(invalid(text));
        }
        Ok(number)
    }

    fn number(&self, text: &str) -> Option<i128> {
        let here = (self.current + 1) as i128;
        if text.is_empty() {
            return Some(here);
        }
        if text.starts_with(['+', '-']) {
            return relative(here, text);
        }
        match text {
            "." => Some(here),
            "$" => Some(self.order.len() as i128),
            "#" => self.previous.map(|index| (index + 1) as i128),
            _ => text.parse().ok(),
        }
    }

    fn destination(&self, text: &str) -> Result<usize, String> {
        if text.is_empty() {
            return Ok(self.order.len() - 1);
        }
        let number = self.address(text, true)?;
        if text.starts_with(['+', '-']) {
            return number.checked_sub(1).ok_or_else(|| invalid(text));
        }
        Ok(number - usize::from(number > self.current))
    }
}

fn invalid(text: &str) -> String {
    alloc::format!("E475: Invalid argument: {text}")
}

fn relative(here: i128, text: &str) -> Option<i128> {
    let tail = &text[1..];
    let distance = if tail.is_empty() { 1 } else { tail.parse().ok()? };
    if text.starts_with('+') {
        here.checked_add(distance)
    } else {
        here.checked_sub(distance)
    }
}

fn read_current(
    call: &mut windows::Call<'_, &dyn Calls>,
) -> Result<windows::Current, Error> {
    call.current()
}
