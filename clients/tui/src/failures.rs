//! A refused operation is presented once while it keeps failing.

use super::{BTreeMap, Error, Frame, NONE, ROOT, Rd, String, Tui};
use alloc::format;
use reovim_sdk::{cell, ops};

#[derive(Default)]
pub struct Failures {
    pub(super) active: BTreeMap<(&'static str, Rd), Repeated>,
    pub(super) row: Option<String>,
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
        if self
            .failures
            .active
            .values()
            .any(|failure| self.failures.row.as_ref() == Some(&failure.message))
        {
            return;
        }
        self.failures.row = Some(message);
        self.moved = true;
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

    fn log_failure(&self, message: &str) {
        let ctx = self.ctx();
        // The command row carries the warning. Informational log entries
        // keep notifications from showing it again or refreshing its expiry.
        if let Ok(log) = cell::resolve(&ctx, ROOT, "/sys/log") {
            let _ = ops::put(&ctx, log, format!("<6>{message}").into_bytes());
        }
    }

    pub(super) fn show_failure(&self, frame: &mut Frame, cols: u16, rows: u16) {
        let Some(text) = &self.failures.row else { return };
        if self.chrome.focused() {
            return;
        }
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
