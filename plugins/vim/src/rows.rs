//! Screen motion pauses before consuming its operator or selection.

use crate::{Effect, Motion, Vim};
use reovim_client_api::chrome::rows::Position;

/// A screen-row request answered by the Client-owned layout service.
///
/// The host supplies the actual draft/revision and calls [`Vim::row_found`].
///
/// ```
/// use reovim_plugin_vim::RowWant;
/// let request = RowWant {
///     epoch: 1, at: 0, delta: 1, want: None, scroll: None,
/// };
/// assert_eq!(request.delta, 1);
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowWant {
    /// The engine continuation; only its matching reply may resume.
    pub epoch: u64,
    /// Current source byte, on a UTF-8 boundary.
    pub at: usize,
    /// Signed source-bearing display rows to advance.
    pub delta: i64,
    /// None infers the current screen column; MAX retains end intent.
    pub want: Option<u64>,
    /// Window-top policy, absent for a cursor screen-row motion.
    pub scroll: Option<Scroll>,
}

/// A window-top move resolved by the same display-row provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scroll {
    /// Scroll display rows, moving the cursor only to keep it visible.
    Rows,
    /// A full page, retaining Vim's two-row overlap at the final page.
    Page,
    /// Move the cursor and viewport together by half a page.
    Half,
    /// Place the cursor at the top, center or bottom of the window.
    Align,
    /// Align the bottom with scrolloff limited by the end of the Buffer.
    Bottom(u64),
    /// Shift the text window by display cells, or align to its start/end.
    /// ```
    /// use reovim_client_api::{Key, NONE, keyboard::Press, origin};
    /// use reovim_plugin_vim::{Effect, Scroll, Vim, keyed};
    /// let mut vim = Vim::default();
    /// let press = Press { key: 0, when: 0, source: NONE };
    /// let mut key = |c| vim.key(keyed(Key::Char(c), origin::TYPED, &press));
    /// key('z');
    /// let Effect::Rows(move_by) = key('l') else { panic!("expected pan") };
    /// assert_eq!((move_by.scroll, move_by.delta), (Some(Scroll::Side), 1));
    /// ```
    Side,
    /// Place the cursor near the first visible column.
    Start,
    /// Place the cursor near the last visible column.
    End,
}

#[derive(Debug)]
pub struct Waiting {
    pub request: RowWant,
    origin: usize,
    motion: Motion,
    n: usize,
    fed: (bool, bool),
    /// The text has fewer rows than were asked for.
    short: bool,
}

impl Waiting {
    pub const fn scroll(request: RowWant, origin: usize) -> Self {
        Self {
            request,
            origin,
            motion: Motion::ScreenDown,
            n: 1,
            fed: (false, false),
            short: false,
        }
    }
}

impl Vim {
    pub(crate) const fn reflowed(&mut self) {
        self.row_want = None;
        let want =
            if self.window.want == usize::MAX { Some(u64::MAX) } else { None };
        if let Some(waiting) = &mut self.row_wait {
            waiting.request.want = want;
        }
    }

    pub(crate) fn row_wanting(
        &mut self,
        motion: Motion,
        n: usize,
    ) -> Option<Effect> {
        if (!self.window.view_options.wrap && !self.window.folds.has_closed())
            || self.row_answer.is_some()
            || !matches!(motion, Motion::ScreenDown | Motion::ScreenUp)
        {
            return None;
        }
        let count = self
            .pending
            .operator
            .map_or(1, |(_, n)| n.max(1))
            .saturating_mul(n);
        let count = i64::try_from(count).unwrap_or(i64::MAX);
        let request = RowWant {
            epoch: self.continuing(),
            at: self.window.cursor,
            delta: if motion == Motion::ScreenUp { -count } else { count },
            scroll: None,
            want: self.row_want.or_else(|| {
                (self.window.want == usize::MAX).then_some(u64::MAX)
            }),
        };
        self.row_wait = Some(Waiting {
            origin: self.window.cursor,
            request: request.clone(),
            motion,
            n,
            fed: (self.macros.fed, self.repeat.replaying),
            short: false,
        });
        Some(Effect::Rows(request))
    }

    /// The request retained unchanged while the provider reports Stale.
    ///
    /// ```
    /// use reovim_plugin_vim::Vim;
    /// assert_eq!(Vim::default().row_wants(), None);
    /// ```
    #[must_use]
    pub fn row_wants(&self) -> Option<RowWant> {
        self.row_wait.as_ref().map(|waiting| waiting.request.clone())
    }

    /// The reply to the request under way lies fewer rows on than it
    /// asked for. As nvim, `gj` and `gk` then go as far as they can and
    /// are refused, with the operator that waits, when lines wrap.
    ///
    /// ```
    /// use reovim_client_api::{Key, NONE, keyboard::Press, origin};
    /// use reovim_client_api::chrome::rows::Position;
    /// use reovim_plugin_vim::{Effect, Vim, keyed};
    /// let mut vim = Vim::default();
    /// vim.loaded(b"ab\ncd\n");
    /// vim.set("wrap");
    /// let press = Press { key: 0, when: 0, source: NONE };
    /// let mut last = Effect::Nothing;
    /// for c in "d9gj".chars() {
    ///     last = vim.key(keyed(Key::Char(c), origin::TYPED, &press));
    /// }
    /// let Effect::Rows(want) = last else { panic!("a row request") };
    /// vim.row_short();
    /// vim.row_found(want.epoch, Position { cursor: 3, top: 0, want: 0 });
    /// assert_eq!((vim.text(), vim.position()), ("ab\ncd\n", (1, 0)));
    /// ```
    pub const fn row_short(&mut self) {
        if let Some(waiting) = &mut self.row_wait {
            waiting.short = self.window.view_options.wrap;
        }
    }

    /// Apply a reply only to its current request and UTF-8 source position.
    /// The pending operator and Visual selection keep their normal policy.
    ///
    /// ```
    /// use reovim_plugin_vim::{Effect, Vim};
    /// use reovim_client_api::chrome::rows::Position;
    /// let mut vim = Vim::default();
    /// let reply = Position { cursor: 0, top: 0, want: 0 };
    /// assert_eq!(vim.row_found(1, reply), Effect::Nothing);
    /// ```
    pub fn row_found(&mut self, epoch: u64, mut position: Position) -> Effect {
        let Some(waiting) = self.row_wait.take() else {
            return Effect::Nothing;
        };
        if epoch != waiting.request.epoch {
            self.row_wait = Some(waiting);
            return Effect::Nothing;
        }
        let origin = self.origin() as u64;
        let end = origin + self.buffer_state.text.len() as u64;
        let resident = origin..=end;
        if self.is_paged()
            && !(resident.contains(&position.cursor)
                && resident.contains(&position.top))
        {
            self.interrupted();
            return self
                .error("Screen-row target is outside the resident page");
        }
        position.cursor -= origin;
        position.top -= origin;
        let at = usize::try_from(position.cursor).unwrap_or(usize::MAX);
        if self.window.cursor != waiting.origin
            || !self.buffer_state.text.is_char_boundary(at)
            || !self
                .buffer_state
                .text
                .is_char_boundary(crate::counted(position.top))
        {
            self.interrupted();
            return Effect::Nothing;
        }
        if waiting.request.scroll.is_some() {
            self.pending = crate::Pending::default();
            return self.row_scrolled(&waiting.request, &position);
        }
        self.row_answer = Some(position);
        if waiting.short {
            self.pending.operator = None;
            self.ring();
        }
        let fed = core::mem::replace(&mut self.macros.fed, waiting.fed.0);
        let replay =
            core::mem::replace(&mut self.repeat.replaying, waiting.fed.1);
        let before = self.position();
        let effect = if matches!(self.mode, crate::Mode::Visual(_)) {
            self.refusable(|vim| vim.visual_motion(waiting.motion, waiting.n))
        } else {
            self.motion(waiting.motion, waiting.n)
        };
        self.row_answer = None;
        let effect = self.around(before, false, effect);
        self.macros.fed = fed;
        self.repeat.replaying = replay;
        effect
    }

    pub(crate) fn row_move(&mut self, down: bool, n: usize) -> Effect {
        let Some(position) = self.row_answer.take() else {
            return self.verticals(down, n);
        };
        let effect = self.row_apply(&position);
        if effect == Effect::Nothing {
            self.ring();
        }
        effect
    }

    /// A page's keys would scroll another window again: the selection
    /// they moved the end of is repeated by its size.
    fn row_scrolled(
        &mut self,
        request: &RowWant,
        position: &Position,
    ) -> Effect {
        let from = self.window.cursor;
        let want = self.window.want;
        let effect = self.row_apply(position);
        // No key's turn ends here: left set, the next key's motion
        // would not move the wanted column.
        self.keep_want = false;
        if !matches!(
            request.scroll,
            Some(Scroll::Side | Scroll::Start | Scroll::End)
        ) {
            self.kept_column(from, want);
        }
        if !matches!(self.mode, crate::Mode::Visual(_)) {
            self.repeat.record.clear();
        } else if matches!(
            request.scroll,
            Some(Scroll::Half | Scroll::Page | Scroll::Rows)
        ) {
            self.scrolled_from(from);
        }
        effect
    }

    fn row_apply(&mut self, position: &Position) -> Effect {
        self.window.top = self.pos_at(crate::counted(position.top)).line;
        self.window.row_top =
            Some(self.origin() + crate::counted(position.top));
        self.row_want = Some(position.want);
        let effect = self.go_clamped(crate::counted(position.cursor));
        self.window.want =
            if position.want == u64::MAX { usize::MAX } else { self.wanted() };
        self.keep_want = true;
        effect
    }
}
