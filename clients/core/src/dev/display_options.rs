//! Choices of the person at this Client, one cell each.
use super::{Calls, Dev, Error, Flags, Held, Kind, Part, Rd, State, Vec};
use alloc::format;
use reovim_client_api::windows::{
    AUTORESIZE, AUTOZOOM, FOCUSCOLUMNS, MANUAL_SIZE, UPSTREAM,
};

/// What `upstream` is until the person sets it.
pub(super) const ASK: &str = "ask";

/// The cells below `display/0/options`.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Choice {
    Showtabline,
    Scrollbar,
    Autoresize,
    Autozoom,
    FocusColumns,
    Upstream,
}

impl State {
    pub(super) fn chosen(&self, choice: Choice) -> Vec<u8> {
        let on = match choice {
            Choice::Showtabline => self.showtabline,
            Choice::Scrollbar => u8::from(self.scrollbar),
            Choice::Autoresize => u8::from(self.model.autoresize),
            Choice::Autozoom => u8::from(self.model.autozoom),
            Choice::FocusColumns => u8::from(self.focus_columns),
            Choice::Upstream => {
                return format!("{}\n", self.upstream).into_bytes();
            }
        };
        format!("{on}\n").into_bytes()
    }
}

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
        for (name, choice) in [
            ("showtabline", Choice::Showtabline),
            ("scrollbar", Choice::Scrollbar),
            (AUTORESIZE, Choice::Autoresize),
            (AUTOZOOM, Choice::Autozoom),
            (FOCUSCOLUMNS, Choice::FocusColumns),
            (UPSTREAM, Choice::Upstream),
        ] {
            self.add(ctx, options, name, rw, Held::Choice(choice))?;
        }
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

    pub(super) fn choose(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        choice: Choice,
        bytes: &[u8],
    ) -> Result<usize, Error> {
        match choice {
            Choice::Showtabline => self.tabline_option(ctx, rd, bytes),
            Choice::Upstream => self.upstream_option(ctx, rd, bytes),
            choice => self.boolean_option(ctx, rd, choice, bytes),
        }
    }

    fn upstream_option(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        bytes: &[u8],
    ) -> Result<usize, Error> {
        let value = [ASK, "follow", "keep"]
            .into_iter()
            .find(|name| name.as_bytes() == bytes.trim_ascii())
            .ok_or(Error::Invalid)?;
        let previous =
            core::mem::replace(&mut self.state.borrow_mut().upstream, value);
        if previous != value {
            ctx.changed(rd, Kind::Modify)?;
        }
        Ok(bytes.len())
    }

    fn tabline_option(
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

    fn boolean_option(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        choice: Choice,
        bytes: &[u8],
    ) -> Result<usize, Error> {
        let value = match bytes.trim_ascii() {
            b"0" => false,
            b"1" => true,
            _ => return Err(Error::Invalid),
        };
        let mut state = self.state.borrow_mut();
        if choice == Choice::Autoresize
            && value
            && state.model.changing
            && !state.model.autoresize
        {
            return Err(Error::Busy);
        }
        let setting = match choice {
            Choice::Scrollbar => &mut state.scrollbar,
            Choice::Autoresize => &mut state.model.autoresize,
            Choice::Autozoom => &mut state.model.autozoom,
            Choice::FocusColumns => &mut state.focus_columns,
            Choice::Showtabline | Choice::Upstream => {
                return Err(Error::Invalid);
            }
        };
        if *setting == value {
            return Ok(bytes.len());
        }
        *setting = value;
        drop(state);
        ctx.changed(rd, Kind::Modify)?;
        if choice == Choice::Autoresize && value {
            self.model_change(|| self.fit_enabled(ctx))?;
        }
        Ok(bytes.len())
    }
}
