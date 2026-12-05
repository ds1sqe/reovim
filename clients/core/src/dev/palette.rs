//! Client-owned theme data; sgr owns validation and resolution.

use super::{Calls, Dev, Error, Kind, Rd};
use alloc::vec::Vec;
use reovim_client_api::chrome::theme;
use reovim_sdk::{look, sgr};

pub(super) fn preset(alternate: bool) -> theme::Theme {
    if !alternate {
        return theme::Theme {
            name: "default".into(),
            meanings: Vec::new(),
            captures: Vec::new(),
        };
    }
    let entry = |name: &str, style| theme::Entry { name: name.into(), style };
    theme::Theme {
        name: "alternate".into(),
        meanings: alloc::vec![
            entry(
                "normal",
                look::fg(look::rgb(225, 235, 245))
                    | look::bg(look::rgb(20, 25, 35))
            ),
            entry(
                "statusline",
                look::fg(look::rgb(255, 220, 140))
                    | look::bg(look::rgb(45, 55, 75))
            ),
            entry(
                "bufferline",
                look::fg(look::rgb(150, 170, 195))
                    | look::bg(look::rgb(30, 35, 50))
            ),
            entry(
                "bufferline.current",
                look::BOLD | look::fg(look::rgb(255, 220, 140))
            ),
            entry(
                "minibuffer",
                look::fg(look::rgb(220, 200, 245))
                    | look::bg(look::rgb(25, 30, 45))
            ),
            entry(
                "notification",
                look::fg(look::rgb(255, 195, 160))
                    | look::bg(look::rgb(45, 30, 40))
            ),
            entry(
                "picker",
                look::fg(look::rgb(190, 220, 235))
                    | look::bg(look::rgb(25, 40, 50))
            ),
            entry(
                "whichkey",
                look::fg(look::rgb(190, 235, 210))
                    | look::bg(look::rgb(25, 45, 40))
            ),
            entry("panel.background", look::bg(look::rgb(14, 18, 27))),
            entry("number", look::fg(look::rgb(120, 180, 220))),
            entry(
                "number.current",
                look::BOLD | look::fg(look::rgb(255, 200, 80))
            ),
            entry("cursorline", look::bg(look::rgb(35, 45, 65))),
            entry("colorcolumn", look::bg(look::rgb(60, 45, 65))),
            entry(
                "selection",
                look::INVERSE | look::fg(look::rgb(255, 200, 80))
            ),
        ],
        captures: alloc::vec![
            entry("keyword", look::BOLD | look::fg(look::rgb(220, 150, 240))),
            entry("string", look::fg(look::rgb(150, 220, 170))),
            entry("comment", look::ITALIC | look::fg(look::rgb(130, 150, 170))),
        ],
    }
}

impl theme::Api for Dev {
    fn current(&self, _: &dyn Calls, _: Rd) -> Result<theme::Theme, Error> {
        Ok(self.state.borrow().theme.clone())
    }

    fn set(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        value: theme::Theme,
    ) -> Result<(), Error> {
        validate(&value)?;
        let mut state = self.state.borrow_mut();
        if state.theme == value {
            return Ok(());
        }
        state.theme = value;
        drop(state);
        ctx.changed(rd, Kind::Modify)
    }
}

fn validate(value: &theme::Theme) -> Result<(), Error> {
    if value.name.len() > 64
        || value.name.chars().any(char::is_control)
        || value.meanings.len() > 256
        || value.captures.len() > 1024
        || value.meanings.iter().any(|entry| entry.name.len() > 128)
    {
        return Err(Error::Invalid);
    }
    sgr::Theme::new(&pairs(&value.meanings), &pairs(&value.captures))?;
    Ok(())
}

fn pairs(entries: &[theme::Entry]) -> Vec<(&str, u64)> {
    entries.iter().map(|entry| (entry.name.as_str(), entry.style)).collect()
}
