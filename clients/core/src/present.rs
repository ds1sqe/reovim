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

/// Opt-in same-thread frame attribution, supplied by the hosted adapter.
///
/// Durations are nanoseconds. Tokens and looks are disjoint nested scopes;
/// slices are nested syntax evidence and must not be added to those scopes.
#[derive(Clone, Copy, Debug, Default)]
pub struct FrameTrace {
    /// Thread CPU consumed during frame construction.
    pub frame_cpu: u64,
    /// Thread CPU consumed during output handoff.
    pub handoff_cpu: u64,
    /// Token service `[wall, thread CPU]`.
    pub tokens: [u64; 2],
    /// Plugin looks service `[wall, thread CPU]`.
    pub looks: [u64; 2],
    /// Public syntax slice counter deltas `[wall, thread CPU]`.
    pub slices: [u64; 2],
    /// Observer work outside frame/handoff `[wall, thread CPU]`.
    pub observer: [u64; 2],
}

#[derive(Clone, Copy, Default)]
struct Recent {
    sequence: u64,
    frame: u64,
    handoff: u64,
    trace: Option<FrameTrace>,
}

pub(crate) struct Observations {
    stages: [Timing; 3],
    same: u64,
    quit: u64,
    pending: Option<(u64, u64)>,
    recent: [Recent; 64],
    next: usize,
}

impl Default for Observations {
    fn default() -> Self {
        Self {
            stages: Default::default(),
            same: 0,
            quit: 0,
            pending: None,
            recent: [Recent::default(); 64],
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
        self.recent[self.next] =
            Recent { sequence: seq, frame, handoff, trace: None };
        self.next = (self.next + 1) % self.recent.len();
    }

    pub(crate) const fn trace(
        &mut self,
        trace: FrameTrace,
    ) -> Result<(), reovim_kernel_interface::Error> {
        let last = (self.next + self.recent.len() - 1) % self.recent.len();
        let recent = &mut self.recent[last];
        if recent.sequence == 0
            || recent.sequence != self.stages[Stage::Frame.index()].attempts
            || self.pending.is_some()
            || recent.trace.is_some()
        {
            return Err(reovim_kernel_interface::Error::Invalid);
        }
        recent.trace = Some(trace);
        Ok(())
    }

    pub(crate) const fn unpresented(&mut self, quit: bool) {
        let count = if quit { &mut self.quit } else { &mut self.same };
        *count = count.saturating_add(1);
    }

    pub(crate) fn render(&self) -> String {
        let mut text = format!("same {}\nquit {}\n", self.same, self.quit);
        for row in self.recent.iter().filter(|row| row.sequence != 0) {
            row.render(&mut text);
        }
        for (name, t) in ["frame", "handoff", "input"].iter().zip(&self.stages)
        {
            t.render(&mut text, name);
        }
        text
    }
}

impl Recent {
    fn render(&self, text: &mut String) {
        let seq = self.sequence;
        let _ = writeln!(text, "recent.{seq}.frame_ns {}", self.frame);
        let _ = writeln!(text, "recent.{seq}.handoff_ns {}", self.handoff);
        if let Some(trace) = self.trace {
            trace.render(text, seq);
        }
    }
}

impl FrameTrace {
    fn render(&self, text: &mut String, seq: u64) {
        let fields = [
            ("frame_cpu_ns", self.frame_cpu),
            ("handoff_cpu_ns", self.handoff_cpu),
            ("tokens_wall_ns", self.tokens[0]),
            ("tokens_cpu_ns", self.tokens[1]),
            ("looks_wall_ns", self.looks[0]),
            ("looks_cpu_ns", self.looks[1]),
            ("slice_wall_ns", self.slices[0]),
            ("slice_cpu_ns", self.slices[1]),
            ("observer_wall_ns", self.observer[0]),
            ("observer_cpu_ns", self.observer[1]),
        ];
        for (name, value) in fields {
            let _ = writeln!(text, "recent.{seq}.{name} {value}");
        }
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
    fn traces_attach_once_to_a_completed_frame_and_expire_with_it() {
        let mut held = Observations::default();
        let trace = super::FrameTrace {
            looks: [19, 7],
            ..super::FrameTrace::default()
        };
        assert!(held.trace(trace).is_err());
        held.record(Stage::Frame, Some(40), false);
        assert!(held.trace(trace).is_err());
        held.record(Stage::Handoff, Some(3), false);
        held.trace(trace).unwrap();
        assert!(held.trace(trace).is_err());
        let text = held.render();
        assert!(text.contains("recent.1.looks_wall_ns 19\n"));
        assert!(text.contains("recent.1.looks_cpu_ns 7\n"));
        for _ in 0..64 {
            held.record(Stage::Frame, Some(2), false);
            held.record(Stage::Handoff, Some(1), false);
        }
        let text = held.render();
        assert!(!text.contains("recent.1."));
        assert!(!text.contains("looks_wall_ns"));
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
