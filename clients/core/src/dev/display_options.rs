//! Shared presentation choices for this Client.
use super::{Calls, Dev, Error, Flags, Held, Kind, Part, Rd};
use reovim_client_api::windows::{
    AUTORESIZE, AUTOZOOM, FOCUSCOLUMNS, MANUAL_SIZE,
};

impl Dev {
    pub(super) fn display_cells(
        &self,
        ctx: &dyn Calls,
        home: Rd,
    ) -> Result<(), Error> {
        let rw = (Flags::READ.union(Flags::WRITE), &[][..]);
        let dir = (Flags::READ.union(Flags::CONTAINER), &[][..]);
        let display = self.add(ctx, home, "display", dir, Held::Dir)?;
        let screen = self.add(ctx, display, "0", dir, Held::Dir)?;
        self.add(ctx, screen, "text", rw, Held::Display(Part::Text))?;
        let options = self.add(ctx, screen, "options", dir, Held::Dir)?;
        self.add(ctx, options, "showtabline", rw, Held::Showtabline)?;
        self.add(ctx, options, "scrollbar", rw, Held::Scrollbar)?;
        self.add(ctx, options, AUTORESIZE, rw, Held::Autoresize)?;
        self.add(ctx, options, AUTOZOOM, rw, Held::Autozoom)?;
        self.add(ctx, options, FOCUSCOLUMNS, rw, Held::FocusColumns)?;
        let info = self.add(ctx, screen, "info", dir, Held::Dir)?;
        self.add(ctx, info, "rows", rw, Held::Display(Part::Rows))?;
        self.add(ctx, info, "cols", rw, Held::Display(Part::Cols))?;
        let rd = self.add(
            ctx,
            info,
            MANUAL_SIZE,
            (Flags::READ, &[]),
            Held::ManualSize,
        )?;
        self.state.borrow_mut().manual_size.0 = rd;
        Ok(())
    }

    pub(super) fn sized_by_hand(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let mut state = self.state.borrow_mut();
        let (rd, count) = &mut state.manual_size;
        *count = count.wrapping_add(1);
        let rd = *rd;
        drop(state);
        ctx.changed(rd, Kind::Modify)?;
        self.notify_windows(ctx)
    }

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
            Held::Autozoom => &mut state.model.autozoom,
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
