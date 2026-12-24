//! A closed fold opens when the cursor is moved into it.

use crate::operator::Motion;
use crate::{Effect, Vim};

/// The kinds of move that open the closed fold they end in: nvim's
/// default `'foldopen'`.
const FOLDOPEN: [&str; 8] =
    ["block", "hor", "mark", "percent", "quickfix", "search", "tag", "undo"];

impl Motion {
    /// Its kind in `'foldopen'`; none for one that opens no fold in any
    /// setting. A mark's is told where it lands, in `jump_to`.
    const fn fold_kind(self) -> Option<&'static str> {
        Some(match self {
            Self::Left
            | Self::Back { .. }
            | Self::Right
            | Self::LineStart
            | Self::FirstNonBlank
            | Self::LineEnd
            | Self::WordForward { .. }
            | Self::WordBack { .. }
            | Self::WordEnd { .. }
            | Self::Find(..)
            | Self::FindAgain { .. } => "hor",
            Self::Percent => "percent",
            Self::Search { .. }
            | Self::SearchAgain { .. }
            | Self::Star { .. } => "search",
            Self::High | Self::Middle | Self::Low | Self::Line(_) => "jump",
            _ => return None,
        })
    }
}

impl Vim {
    /// `motion` ran whole, `n` times, from the line that starts at `from`.
    pub(crate) fn ended(
        &mut self,
        motion: Motion,
        n: usize,
        from: usize,
        effect: &Effect,
    ) {
        let reached = match motion {
            // These succeed where they are.
            Motion::LineStart | Motion::FirstNonBlank => true,
            Motion::LineEnd if n == 1 => true,
            Motion::Percent => self.line_start(self.window.cursor) != from,
            _ => *effect == Effect::Moved,
        };
        if reached && let Some(kind) = motion.fold_kind() {
            self.reached(kind);
        }
    }

    /// A move of `kind` is over: the closed fold it is in opens if the
    /// kind is one of [`FOLDOPEN`]. As in nvim an operator's motion
    /// opens none, nor does a macro's or a repeat's.
    pub(crate) fn reached(&mut self, kind: &str) {
        let typed = !self.macros.fed && !self.pending.running;
        if !typed || !FOLDOPEN.contains(&kind) {
            return;
        }
        self.window.folds.reveal = self.window.folds.pending();
        if !self.window.folds.reveal {
            self.open_fold();
        }
    }
}
