//! Optional wheel decay, admitted one deadline at a time.

use crate::{Error, Tui, ops};
use reovim_client_api::{
    NONE,
    windows::{pointer, scrolling},
};
use reovim_kernel_interface::{Calls, Rd};

const INTERVAL: u64 = 16_000_000;

#[derive(Default)]
pub struct Kinetic {
    motion: Option<Motion>,
}

struct Motion {
    window: Rd,
    over: Rd,
    delta: i64,
    when: u64,
    top: u64,
}

impl Kinetic {
    pub const fn clear(&mut self) {
        self.motion = None;
    }

    pub fn settled(&mut self, same: bool) {
        if same && self.motion.as_ref().is_some_and(|motion| motion.when == 0) {
            self.clear();
        }
    }
}

impl Tui {
    pub(super) fn kinetic_event(
        &mut self,
        event: &pointer::Event,
    ) -> Result<(), Error> {
        if event.action != 3 {
            return Ok(());
        }
        self.kinetic.clear();
        if event.window == NONE
            || event.host_momentum
            || event.dy / 2 == 0
            || !self.kinetic_enabled()?
        {
            return Ok(());
        }
        let Some(metrics) = self.pointer_metrics(event.window) else {
            return Ok(());
        };
        self.kinetic.motion = Some(Motion {
            window: event.window,
            over: metrics.stamp.over,
            delta: event.dy / 2,
            when: 0,
            top: metrics.top,
        });
        Ok(())
    }

    pub(super) fn kinetic_tick(&mut self) -> Result<(), Error> {
        let Some(motion) = self.kinetic.motion.as_ref() else { return Ok(()) };
        if motion.when == 0 {
            return Ok(());
        }
        let now = self.chrome.now(&self.ctx())?;
        if now < motion.when {
            return Ok(());
        }
        let motion = self.kinetic.motion.take().ok_or(Error::Gone)?;
        let Some(metrics) = self.pointer_metrics(motion.window) else {
            return Ok(());
        };
        if metrics.top == motion.top
            || metrics.stamp.over != motion.over
            || !self.kinetic_enabled()?
        {
            return Ok(());
        }
        let event = pointer::Event {
            seq: 0,
            when: 0,
            source: NONE,
            window: motion.window,
            mapping: metrics.stamp.mapping,
            row: 0,
            col: 0,
            action: 3,
            button: 0,
            modifiers: 0,
            dy: motion.delta,
            dx: 0,
            host_momentum: false,
        };
        ops::write(
            &self.ctx(),
            self.cells.pointer,
            0,
            reovim_sdk::encode(&event),
        )?;
        if motion.delta / 2 != 0 {
            self.kinetic.motion = Some(Motion {
                delta: motion.delta / 2,
                when: 0,
                top: metrics.top,
                ..motion
            });
        }
        Ok(())
    }

    pub(super) fn kinetic_wait(&self, maximum: u64) -> Result<u64, Error> {
        let Some(motion) = &self.kinetic.motion else { return Ok(maximum) };
        if motion.when == 0 {
            return Ok(maximum);
        }
        let now = self.chrome.now(&self.ctx())?;
        Ok(maximum.min(motion.when.saturating_sub(now).div_ceil(1_000_000)))
    }

    pub(super) fn kinetic_drawn(&mut self) -> Result<(), Error> {
        if self.kinetic.motion.as_ref().is_none_or(|motion| motion.when != 0) {
            return Ok(());
        }
        let now = self.chrome.now(&self.ctx())?;
        self.kinetic.motion.as_mut().ok_or(Error::Gone)?.when =
            now.saturating_add(INTERVAL);
        Ok(())
    }

    fn kinetic_enabled(&self) -> Result<bool, Error> {
        let ctx = self.ctx();
        let mut calls: &dyn Calls = &ctx;
        scrolling::Call(&mut calls, self.cells.scrolling).kinetic()
    }
}
