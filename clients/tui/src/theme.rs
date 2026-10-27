//! One watched Client palette, resolved only when its data changes.

use alloc::vec::Vec;
use reovim_client_api::chrome::theme;
use reovim_kernel_interface::{Calls, Error, Event, Handle, Kind, Rd, Rights};
use reovim_sdk::{cell, ops, sgr};

pub struct Theme {
    pub rd: Rd,
    h: Handle,
    pub values: sgr::Theme,
}

impl Theme {
    pub fn open(mut ctx: &dyn Calls, dev: Rd) -> Result<Self, Error> {
        let rd = cell::resolve(ctx, dev, "theme")?;
        let h = ctx.open(rd, Rights::READ)?;
        let values = resolve(&theme::Call(&mut ctx, h).current()?)?;
        let _watching = ops::watch(ctx, rd)?;
        Ok(Self { rd, h, values })
    }

    pub fn update(
        &mut self,
        mut ctx: &dyn Calls,
        events: &[Event],
    ) -> Result<bool, Error> {
        if !events.iter().any(|e| e.rd == self.rd || e.kind == Kind::Overflow) {
            return Ok(false);
        }
        self.values = resolve(&theme::Call(&mut ctx, self.h).current()?)?;
        Ok(true)
    }
}

fn resolve(value: &theme::Theme) -> Result<sgr::Theme, Error> {
    sgr::Theme::new(&pairs(&value.meanings), &pairs(&value.captures))
}

fn pairs(entries: &[theme::Entry]) -> Vec<(&str, u64)> {
    entries.iter().map(|entry| (entry.name.as_str(), entry.style)).collect()
}

pub fn colored_background(style: u64) -> bool {
    let background = style & reovim_sdk::look::bg(u32::MAX);
    background != 0
        && background != reovim_sdk::look::bg(reovim_sdk::look::DEFAULT)
}

pub fn normal(theme: &sgr::Theme) -> u64 {
    // At the bottom, default fields already describe an unpainted cell.
    let style = theme.look(sgr::NORMAL);
    if style == sgr::look(sgr::NORMAL) { 0 } else { style }
}

pub fn region(theme: &sgr::Theme, role: &str) -> u64 {
    let meaning = match role {
        "bufferline" => sgr::BUFFERLINE,
        "statusline" => sgr::STATUSLINE,
        "minibuffer" => sgr::MINIBUFFER,
        "notification" => sgr::NOTIFICATION,
        "picker" => sgr::PICKER,
        "whichkey" => sgr::WHICHKEY,
        _ => sgr::NORMAL,
    };
    reovim_sdk::look::over(normal(theme), theme.look(meaning))
}
