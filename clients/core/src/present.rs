//! Presentation observations supplied by a hosted adapter's monotonic clock.
//!
//! The READ present cell retains totals and 64 successful timed frame/handoff
//! pairs as `recent.<frame-sequence>.frame_ns` and `.handoff_ns`. A frame's
//! sequence is its `frame.attempts` value. Old entries expire; detect gaps.
//! Hosted adapters record only enabled probes. Recording allocates no memory;
//! rendering a per-handle snapshot allocates outside the presentation path.
//!
//! ```
//! use reovim_client::present::Stage;
//! let stage = Stage::Handoff;
//! assert_eq!(stage, Stage::Handoff);
//! ```

use alloc::format;
use alloc::string::String;
use core::fmt::Write as _;

/// The boundary timed by a presentation adapter.
///
/// ```
/// use reovim_client::present::Stage;
/// let stage = Stage::Frame;
/// assert_ne!(stage, Stage::Input);
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stage {
    /// Layout through semantic display publication, before output encoding.
    /// Example: `Stage::Frame` surrounds `Tui::frame`.
    Frame,
    /// Output encoding through the adapter's successful flush.
    /// Example: `Stage::Handoff` surrounds ANSI encoding and stdout flush.
    Handoff,
    /// Admitted input through its frame's output flush.
    /// Example: `Stage::Input` begins before key mapping.
    Input,
}

impl Stage {
    const fn index(self) -> usize {
        match self {
            Self::Frame => 0,
            Self::Handoff => 1,
            Self::Input => 2,
        }
    }
}

#[derive(Default)]
struct Timing {
    attempts: u64,
    failures: u64,
    timed: u64,
    total: u64,
    last: u64,
    max: u64,
}

impl Timing {
    fn render(&self, text: &mut String, name: &str) {
        let fields = [
            ("attempts", self.attempts),
            ("failures", self.failures),
            ("timed", self.timed),
            ("total_ns", self.total),
            ("last_ns", self.last),
            ("max_ns", self.max),
        ];
        for (field, value) in fields {
            let _ = writeln!(text, "{name}.{field} {value}");
        }
    }
}

pub(crate) struct Observations {
    stages: [Timing; 3],
    same: u64,
    quit: u64,
    pending: Option<(u64, u64)>,
    recent: [(u64, u64, u64); 64],
    next: usize,
}

impl Default for Observations {
    fn default() -> Self {
        Self {
            stages: Default::default(),
            same: 0,
            quit: 0,
            pending: None,
            recent: [(0, 0, 0); 64],
            next: 0,
        }
    }
}

impl Observations {
    pub(crate) fn record(
        &mut self,
        stage: Stage,
        ns: Option<u64>,
        failed: bool,
    ) {
        let t = &mut self.stages[stage.index()];
        t.attempts = t.attempts.saturating_add(1);
        t.failures = t.failures.saturating_add(u64::from(failed));
        t.last = ns.unwrap_or(0);
        if let Some(ns) = ns {
            t.timed = t.timed.saturating_add(1);
            t.total = t.total.saturating_add(ns);
            t.max = t.max.max(ns);
        }
        if stage == Stage::Frame {
            self.pending = ns.filter(|_| !failed).map(|ns| (t.attempts, ns));
            return;
        }
        if stage != Stage::Handoff {
            return;
        }
        let Some((seq, frame)) = self.pending.take() else { return };
        let Some(handoff) = ns.filter(|_| !failed) else { return };
        self.recent[self.next] = (seq, frame, handoff);
        self.next = (self.next + 1) % self.recent.len();
    }

    pub(crate) const fn unpresented(&mut self, quit: bool) {
        let count = if quit { &mut self.quit } else { &mut self.same };
        *count = count.saturating_add(1);
    }

    pub(crate) fn render(&self) -> String {
        let mut text = format!("same {}\nquit {}\n", self.same, self.quit);
        for (seq, frame, handoff) in self.recent.iter().filter(|row| row.0 != 0)
        {
            let _ = writeln!(text, "recent.{seq}.frame_ns {frame}");
            let _ = writeln!(text, "recent.{seq}.handoff_ns {handoff}");
        }
        for (name, t) in ["frame", "handoff", "input"].iter().zip(&self.stages)
        {
            t.render(&mut text, name);
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::{Observations, Stage};
    use alloc::format;

    #[test]
    fn recent_frames_pair_durations_and_expire_without_inventing_timings() {
        let mut held = Observations::default();
        for ns in 1..=65 {
            held.record(Stage::Frame, Some(ns), false);
            held.record(Stage::Handoff, Some(ns * 2), false);
        }
        let text = held.render();
        assert!(!text.contains("recent.1."));
        assert!(text.contains("recent.2.frame_ns 2\n"));
        assert!(text.contains("recent.65.frame_ns 65\n"));
        assert!(text.contains("recent.65.handoff_ns 130\n"));
        held.record(Stage::Frame, None, false);
        held.record(Stage::Handoff, Some(3), false);
        held.record(Stage::Frame, Some(4), true);
        held.record(Stage::Handoff, Some(5), false);
        held.record(Stage::Frame, Some(6), false);
        held.record(Stage::Handoff, Some(7), true);
        let text = held.render();
        for seq in 66..=68 {
            assert!(!text.contains(&format!("recent.{seq}.")));
        }
        assert!(text.contains("recent.2.frame_ns 2\n"));
    }

    #[test]
    fn observations_keep_failures_and_disabled_timing_distinct() {
        let mut held = Observations::default();
        held.record(Stage::Input, Some(12), false);
        held.record(Stage::Input, Some(7), true);
        held.record(Stage::Input, None, false);
        held.unpresented(false);
        held.unpresented(true);
        let text = held.render();
        for expected in [
            "input.attempts 3\n",
            "input.failures 1\n",
            "input.timed 2\n",
            "input.total_ns 19\n",
            "input.last_ns 0\n",
            "input.max_ns 12\n",
            "same 1\nquit 1\n",
        ] {
            assert!(text.contains(expected), "{text}");
        }
        held.record(Stage::Frame, Some(u64::MAX), false);
        held.record(Stage::Frame, Some(1), false);
        assert!(
            held.render().contains(&format!("frame.total_ns {}\n", u64::MAX))
        );
    }
}
