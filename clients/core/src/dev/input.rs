//! Keyboard cursors and primary-consumer routing stay in the Client.

use super::{
    Dev, Error, Held, InputStart, PanePart, Rd, Rights, State, Stream, keyboard,
};
use reovim_client_api::keyboard_consumer;
use reovim_kernel_interface::Calls;

pub(super) struct Opening {
    pub(super) window: Rd,
    pub(super) keys: InputStart,
    pub(super) keyboard: Option<u64>,
}

pub(super) struct Consumer<'a> {
    pub(super) dev: &'a Dev,
    pub(super) handle: u64,
}

impl Stream {
    pub(super) fn end(&self) -> u64 {
        self.first + self.held.len() as u64
    }

    pub(super) fn push(&mut self, press: keyboard::Press) {
        self.push_at(self.end(), press);
    }

    pub(super) fn push_at(&mut self, identity: u64, press: keyboard::Press) {
        self.held.push_back((identity, press));
        while self.held.len() > super::RING {
            self.held.pop_front();
            self.first += 1;
        }
    }

    pub(super) fn at(&self, at: u64) -> Option<(u64, keyboard::Press)> {
        let at = at.max(self.first);
        let index = usize::try_from(at - self.first).ok()?;
        self.held.get(index).map(|(_, press)| (at, press.clone()))
    }

    fn global(&self, at: u64, end: u64) -> u64 {
        let index = usize::try_from(at.max(self.first) - self.first);
        index.ok().and_then(|at| self.held.get(at)).map_or(end, |e| e.0)
    }

    fn local(&self, global: u64) -> u64 {
        self.held
            .iter()
            .position(|e| e.0 >= global)
            .map_or_else(|| self.end(), |at| self.first + at as u64)
    }
}

impl State {
    fn primary(&self, window: Rd) -> Option<u64> {
        self.panes.get(&window)?.region.as_ref()?.keyboard
    }

    pub(super) fn input_start(&self, window: Rd) -> Result<InputStart, Error> {
        let pane = self.pane(window)?;
        let Some(slot) =
            self.primary(window).and_then(|h| self.handles.get(&h))
        else {
            return Ok(InputStart {
                local: pane.keys.end(),
                global: self.keys.end(),
            });
        };
        let local = matches!(
            self.cells.get(&slot.rd),
            Some(Held::Within(_, PanePart::Keyboard))
        );
        Ok(if local {
            InputStart {
                local: slot.acknowledged,
                global: pane.keys.global(slot.acknowledged, self.keys.end()),
            }
        } else {
            InputStart {
                local: pane.keys.local(slot.acknowledged),
                global: slot.acknowledged,
            }
        })
    }

    pub(super) fn opened_at(&self, rd: Rd) -> u64 {
        match self.cells.get(&rd) {
            Some(Held::Pointer) => self.pointer.next(),
            Some(Held::Keyboard) => self
                .opening
                .as_ref()
                .map_or_else(|| self.keys.end(), |o| o.keys.global),
            Some(Held::Within(window, PanePart::Keyboard)) => self
                .opening
                .as_ref()
                .filter(|o| o.window == *window)
                .map_or_else(
                    || self.panes.get(window).map_or(0, |p| p.keys.end()),
                    |o| o.keys.local,
                ),
            Some(Held::Attached(root, super::chrome::Part::Keyboard)) => {
                self.bars.get(root).map_or(0, |b| b.keys.end())
            }
            _ => self.keys.end(),
        }
    }

    pub(super) fn opened_keyboard(
        &mut self,
        h: u64,
        rd: Rd,
        rights: Rights,
    ) -> Option<Rd> {
        let opening = self.opening.as_mut()?;
        let keyboard = match self.cells.get(&rd) {
            Some(Held::Keyboard) => true,
            Some(Held::Within(window, PanePart::Keyboard)) => {
                *window == opening.window
            }
            _ => false,
        };
        if keyboard
            && rights.contains(Rights::READ)
            && opening.keyboard.is_none()
        {
            opening.keyboard = Some(h);
            Some(opening.window)
        } else {
            None
        }
    }

    pub(super) fn transfer_keys(
        &mut self,
        from: Rd,
        to: Rd,
    ) -> Result<(), Error> {
        let start = self.input_start(from)?;
        let stream = &self.pane(from)?.keys;
        let pending: super::Vec<_> = stream
            .held
            .iter()
            .enumerate()
            .filter(|(at, _)| stream.first + *at as u64 >= start.local)
            .map(|(_, entry)| entry.clone())
            .collect();
        self.finish_primary(from, self.pane(from)?.keys.end(), self.keys.end());
        let local = self.pane(to)?.keys.end();
        let global = pending.first().map_or_else(|| self.keys.end(), |e| e.0);
        for (identity, press) in pending {
            self.pane_mut(to)?.keys.push_at(identity, press);
        }
        self.finish_primary(to, local, global);
        Ok(())
    }

    fn readable(&self, h: u64) -> Result<(), Error> {
        let slot = self.handles.get(&h).ok_or(Error::Invalid)?;
        let Some(window) = slot.primary_window else { return Ok(()) };
        if self.opening.as_ref().is_some_and(|o| o.keyboard == Some(h)) {
            return Ok(());
        }
        if self.primary(window) != Some(h)
            || self.pane(window)?.handoff.is_some()
            || self.model.active.focused != window
        {
            return Err(Error::Busy);
        }
        Ok(())
    }

    fn finish_primary(&mut self, window: Rd, local: u64, global: u64) {
        let Some(h) = self.primary(window) else { return };
        let Some(slot) = self.handles.get_mut(&h) else { return };
        let at = if matches!(
            self.cells.get(&slot.rd),
            Some(Held::Within(_, PanePart::Keyboard))
        ) {
            local
        } else {
            global
        };
        slot.at = at;
        slot.acknowledged = at;
    }
}

impl Dev {
    fn take_press(
        &self,
        h: u64,
        consume: bool,
        len: usize,
    ) -> Result<keyboard::Press, Error> {
        let mut s = self.state.borrow_mut();
        let slot = s.handles.get(&h).ok_or(Error::Invalid)?;
        s.readable(h)?;
        let stream = match s.cells.get(&slot.rd) {
            Some(Held::Keyboard) => &s.keys,
            Some(Held::Within(window, PanePart::Keyboard)) => {
                &s.pane(*window)?.keys
            }
            _ => return Err(Error::Unsupported),
        };
        let outstanding = slot.at != slot.acknowledged;
        if outstanding && (consume || slot.at < stream.first) {
            return Err(Error::Busy);
        }
        let (at, press) = stream.at(slot.at).ok_or(Error::Busy)?;
        // Keyboard v1 encodes key, clock and source as three u64 fields.
        if len < 3 * super::KEY {
            return Err(Error::NoSpace);
        }
        let slot = s.handles.get_mut(&h).ok_or(Error::Invalid)?;
        if !outstanding {
            slot.acknowledged = at;
        }
        slot.at = at + 1;
        if consume {
            slot.acknowledged = slot.at;
        }
        Ok(press)
    }

    pub(super) fn pressed(
        &self,
        h: u64,
        len: usize,
    ) -> Result<super::Vec<u8>, Error> {
        self.take_press(h, true, len).map(|press| super::encode(&press))
    }
}

impl keyboard_consumer::Api for Consumer<'_> {
    fn take(&self, _: &dyn Calls, _: Rd) -> Result<keyboard::Press, Error> {
        self.dev.take_press(self.handle, false, usize::MAX)
    }

    fn acknowledge(
        &self,
        _: &dyn Calls,
        _: Rd,
        count: u64,
    ) -> Result<(), Error> {
        let mut s = self.dev.state.borrow_mut();
        let slot = s.handles.get_mut(&self.handle).ok_or(Error::Invalid)?;
        if count > slot.at - slot.acknowledged {
            return Err(Error::Invalid);
        }
        slot.acknowledged += count;
        let window = slot.primary_window;
        if let Some(window) = window.filter(|&window| {
            s.primary(window) == Some(self.handle)
                && s.panes.get(&window).is_some_and(|p| p.handoff.is_some())
        }) {
            let start = s.input_start(window)?;
            s.pane_mut(window)?.handoff = Some(start);
        }
        Ok(())
    }
}
