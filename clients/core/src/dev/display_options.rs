//! Shared presentation choices for this Client.
use super::{Calls, Dev, Error, Held, Kind, Rd};

impl Dev {
    pub(super) fn tabline_option(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        bytes: &[u8],
    ) -> Result<usize, Error> {
        let value: u8 = core::str::from_utf8(bytes)
            .map_err(|_| Error::Invalid)?
            .trim()
            .parse()
            .map_err(|_| Error::Invalid)?;
        if value > 2 {
            return Err(Error::Invalid);
        }
        let previous =
            core::mem::replace(&mut self.state.borrow_mut().showtabline, value);
        if previous != value {
            ctx.changed(rd, Kind::Modify)?;
        }
        Ok(bytes.len())
    }

    pub(super) fn boolean_option(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        held: Held,
        bytes: &[u8],
    ) -> Result<usize, Error> {
        let value = match bytes.trim_ascii() {
            b"0" => false,
            b"1" => true,
            _ => return Err(Error::Invalid),
        };
        let mut state = self.state.borrow_mut();
        if held == Held::Autoresize
            && value
            && state.model.changing
            && !state.model.autoresize
        {
            return Err(Error::Busy);
        }
        let setting = match held {
            Held::Scrollbar => &mut state.scrollbar,
            Held::Autoresize => &mut state.model.autoresize,
            Held::FocusColumns => &mut state.focus_columns,
            _ => return Err(Error::Invalid),
        };
        if *setting == value {
            return Ok(bytes.len());
        }
        *setting = value;
        drop(state);
        ctx.changed(rd, Kind::Modify)?;
        if held == Held::Autoresize && value {
            self.model_change(|| self.fit_enabled(ctx))?;
        }
        Ok(bytes.len())
    }
}
