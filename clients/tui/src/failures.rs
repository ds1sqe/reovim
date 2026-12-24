//! A refused operation is presented once while it keeps failing.

use super::{BTreeMap, Error, Frame, NONE, ROOT, Rd, String, Tui};
use alloc::format;
use alloc::vec::Vec;
use reovim_client_api::chrome::notification;
use reovim_kernel_interface::{Calls, Event, Rights};
use reovim_sdk::{cell, ops};

#[derive(Default)]
pub struct Failures {
    pub(super) active: BTreeMap<(&'static str, Rd), Repeated>,
    row: Option<Warning>,
}

struct Warning {
    text: String,
    covered: Option<String>,
}

pub struct Repeated {
    error: Error,
    message: String,
    count: u64,
}

impl Tui {
    /// Observe one service operation between input turns. A refusal requests
    /// a redraw and appears on the command row and in the diagnostic log.
    ///
    /// ```no_run
    /// # fn tick(tui: &mut reovim_client_tui::Tui) {
    /// use reovim_kernel_interface::Error;
    /// assert_eq!(tui.service("discovery", Err::<(), _>(Error::Busy)), None);
    /// # }
    /// ```
    pub fn service<T>(
        &mut self,
        operation: &'static str,
        result: Result<T, Error>,
    ) -> Option<T> {
        self.outcome(operation, NONE, result)
    }

    /// Present and record a one-time failure of a hosted operation.
    ///
    /// ```no_run
    /// # fn refused(tui: &mut reovim_client_tui::Tui) {
    /// tui.notice("log session.log: Denied".into());
    /// let frame = tui.frame(80, 24).unwrap();
    /// assert_eq!(frame.status, "log session.log: Denied");
    /// # }
    /// ```
    pub fn notice(&mut self, message: String) {
        self.log_failure(&message);
        let _ = self.remember_warning(&message);
        if self.failures.active.values().any(|failure| {
            self.failures
                .row
                .as_ref()
                .is_some_and(|row| row.text == failure.message)
        }) {
            return;
        }
        self.failures.row = Some(Warning { text: message, covered: None });
        self.moved = true;
    }

    /// The events of the wire since the last frame. None while a queued
    /// request has the link: that is no failure, and the next frame reads
    /// them before it runs a key.
    pub(super) fn drained(&mut self) -> Option<Vec<Event>> {
        let drain = ops::since(&self.host.own(), self.cursor);
        if drain == Err(Error::Busy) && self.host.wire().owned_waiting() {
            return None;
        }
        self.service("read events", drain).map(|(events, _)| events)
    }

    pub(super) fn outcome<T>(
        &mut self,
        operation: &'static str,
        object: Rd,
        result: Result<T, Error>,
    ) -> Option<T> {
        match result {
            Ok(value) if self.failures.active.is_empty() => Some(value),
            Ok(value) => {
                self.recovered((operation, object));
                Some(value)
            }
            Err(error) => {
                self.refused(operation, object, error);
                None
            }
        }
    }

    #[cold]
    fn refused(&mut self, operation: &'static str, object: Rd, error: Error) {
        if error == Error::Busy && self.host.silent() {
            return;
        }
        let key = (operation, object);
        if let Some(prior) = self.failures.active.get_mut(&key)
            && prior.error == error
        {
            let summary = prior.repeat();
            self.log_summary(summary);
            return;
        }
        self.recovered(key);
        let message = format!("{operation}: {error:?}");
        self.notice(message.clone());
        self.failures.active.insert(key, Repeated { error, message, count: 1 });
    }

    pub(super) fn forget_failures(&mut self, object: Rd) {
        let keys: alloc::vec::Vec<_> = self
            .failures
            .active
            .keys()
            .copied()
            .filter(|(_, rd)| *rd == object)
            .collect();
        for key in keys {
            self.recovered(key);
        }
    }

    pub(super) fn finish_failures(&mut self) {
        for (_, prior) in core::mem::take(&mut self.failures.active) {
            self.log_summary(prior.final_count());
        }
    }

    fn recovered(&mut self, key: (&'static str, Rd)) {
        if let Some(prior) = self.failures.active.remove(&key) {
            self.log_summary(prior.final_count());
        }
    }

    fn log_summary(&self, summary: Option<String>) {
        if let Some(message) = summary {
            self.log_failure(&message);
        }
    }

    pub(super) fn dismiss_warning(&mut self) {
        if self.failures.row.take().is_some() {
            self.moved = true;
        }
    }

    fn remember_warning(&self, message: &str) -> Result<(), Error> {
        let own = self.ctx();
        let mut ctx: &dyn Calls = &own;
        let path = "/self/dev/regions/notification/view";
        let h = ctx.open(cell::resolve(ctx, ROOT, path)?, Rights::WRITE)?;
        let result =
            notification::Call(&mut ctx, h).remember(notification::Entry {
                source: "tui".into(),
                level: 4,
                text: message.into(),
            });
        ops::close(ctx, h)?;
        result
    }

    pub(super) fn report_reconnect(&mut self) {
        let Some(op) = self.host.wire().take_broken_reply() else { return };
        let message = format!("{op}: invalid server reply, reconnected");
        // Notifications already presents error log entries and retains
        // them in history. A separate notice would report this twice.
        let ctx = self.ctx();
        let logged = cell::resolve(&ctx, ROOT, "/sys/log").and_then(|rd| {
            ops::put(&ctx, rd, format!("<3>{message}").into_bytes())
        });
        if logged.is_err() {
            self.notice(message);
        }
    }

    fn log_failure(&self, message: &str) {
        let ctx = self.ctx();
        // The command row carries the warning. Informational log entries
        // keep notifications from showing it again or refreshing its expiry.
        if let Ok(log) = cell::resolve(&ctx, ROOT, "/sys/log") {
            let _ = ops::put(&ctx, log, format!("<6>{message}").into_bytes());
        }
    }

    pub(super) fn show_failure(
        &mut self,
        frame: &mut Frame,
        cols: u16,
        rows: u16,
    ) {
        let Some(warning) = &mut self.failures.row else { return };
        if self.chrome.focused() {
            return;
        }
        // Keep the warning across repaints of the same status only.
        let covered =
            warning.covered.get_or_insert_with(|| frame.status.clone());
        if *covered != frame.status && warning.text != frame.status {
            self.failures.row = None;
            return;
        }
        let text = &warning.text;
        let line = self.chrome.status_line(text, cols, &self.theme.values);
        let row = usize::from(rows.max(1) - 1);
        frame.lines.resize_with(row + 1, Default::default);
        frame.runs.resize_with(row + 1, Default::default);
        frame.lines[row] = line.text;
        frame.runs[row] = line.runs;
        frame.status.clone_from(text);
    }
}

impl Repeated {
    fn final_count(&self) -> Option<String> {
        (self.count > 1 && !self.count.is_power_of_two())
            .then(|| self.summary())
    }

    fn repeat(&mut self) -> Option<String> {
        self.count = self.count.saturating_add(1);
        self.count.is_power_of_two().then(|| self.summary())
    }

    fn summary(&self) -> String {
        format!("{} ({} occurrences)", self.message, self.count)
    }
}
