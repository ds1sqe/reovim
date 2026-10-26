//! Validated floating presentation, separate from Buffer state.

use super::{Calls, Dev, Error, Kind, Rd};
use reovim_client_api::width;
use reovim_client_api::windows::window_looks;

pub(super) struct Decoration<'a> {
    pub(super) dev: &'a Dev,
    pub(super) window: Rd,
}

impl window_looks::Api for Decoration<'_> {
    fn current(
        &self,
        _: &dyn Calls,
        _: Rd,
    ) -> Result<window_looks::Decoration, Error> {
        Ok(self.dev.state.borrow().pane(self.window)?.decoration.clone())
    }

    fn configure(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        value: window_looks::Decoration,
    ) -> Result<(), Error> {
        self.dev.model_change(|| self.configure(ctx, rd, value))
    }
}

impl Decoration<'_> {
    fn configure(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        value: window_looks::Decoration,
    ) -> Result<(), Error> {
        validate(&value)?;
        let mut state = self.dev.state.borrow_mut();
        if !state.model.floats.contains_key(&self.window) {
            return Err(Error::Invalid);
        }
        let pane = state.pane_mut(self.window)?;
        let resized =
            pane.decoration.border.is_empty() != value.border.is_empty();
        pane.decoration = value;
        state.model.revision += u64::from(resized);
        drop(state);
        ctx.changed(rd, Kind::Modify)?;
        ctx.changed(self.window, Kind::Modify)?;
        if resized {
            self.dev.notify_windows(ctx)?;
        }
        Ok(())
    }
}

fn validate(value: &window_looks::Decoration) -> Result<(), Error> {
    if value.border.is_empty() && !value.title.is_empty() {
        return Err(Error::Invalid);
    }
    if !value.border.is_empty() && value.border.len() != 8 {
        return Err(Error::Invalid);
    }
    if value.title.chars().any(char::is_control)
        || value.border.iter().any(|glyph| !single(glyph))
    {
        return Err(Error::Invalid);
    }
    Ok(())
}

fn single(glyph: &str) -> bool {
    let mut chars = glyph.chars();
    chars.next().is_some_and(|c| !c.is_control() && width(c) == 1)
        && chars.next().is_none()
}
