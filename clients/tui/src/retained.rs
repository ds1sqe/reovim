//! Expiry paints the last queried presentation without reading its producers.

mod runs;

use alloc::{rc::Rc, string::String, vec::Vec};
use reovim_client_api::{chrome::view_options::Values, display, looks, window};
use reovim_kernel_interface::{Calls, Error, Event, Kind, Rd};
use reovim_sdk::{cell, decode, ops, walk::ROOT};

use crate::{Pane, Timed, Tui};

#[derive(Clone)]
struct Key {
    view: window::View,
    text: Rc<String>,
    generation: Option<u64>,
    origin: usize,
    source: Option<Rd>,
    providers: Vec<Rd>,
    options: Values,
    size: (usize, usize),
    columns: bool,
    range: (usize, usize),
    folds: crate::folds::Snapshot,
}

impl Key {
    fn compatible(&self, other: &Self) -> bool {
        self.view.over == other.view.over
            && self.source == other.source
            && self.origin == other.origin
            && self.generation == other.generation
            && self.options == other.options
            && self.columns == other.columns
            && self.size == other.size
            && self.folds == other.folds
    }

    fn same(&self, other: &Self) -> bool {
        self.compatible(other)
            && self.view == other.view
            && Rc::ptr_eq(&self.text, &other.text)
            && self.range == other.range
            && self.providers == other.providers
    }

    fn changed(&self, events: &[Event], pane: &Pane) -> bool {
        events.iter().any(|event| {
            matches!(event.kind, Kind::Overflow | Kind::Gone | Kind::Create)
                || event.rd == self.view.over
                || self.source == Some(event.rd)
                || event.rd == pane.window
                || event.rd == pane.options.scrollbar_rd
                || pane.options.source.is_some_and(|(rd, _)| rd == event.rd)
                || self.providers.contains(&event.rd)
                || event.rd == self.folds.source
        })
    }
}

#[derive(Clone)]
pub struct Snapshot {
    key: Key,
    answers: runs::Answers,
    pub runs: Vec<looks::Look>,
    pub lines: Vec<looks::Virtual>,
    pub signs: Vec<looks::Sign>,
    pub tokens: Vec<(u64, display::Run)>,
    pub token_range: Option<(usize, usize)>,
    pub folds: crate::folds::Snapshot,
}

impl Snapshot {
    pub(super) fn invalidate_runs(&mut self, events: &[Event]) {
        self.answers.retain(|rd, _| {
            !events.iter().any(|e| e.rd == *rd || e.kind == Kind::Overflow)
        });
    }

    pub(super) fn deadline(&self) -> Option<u64> {
        self.runs
            .iter()
            .map(|v| v.until)
            .chain(self.lines.iter().map(|v| v.until))
            .chain(self.signs.iter().map(|v| v.until))
            .filter(|until| *until != 0)
            .min()
    }

    fn expire(&mut self, now: u64) {
        self.runs.retain(|v| alive(v.until, now));
        self.lines.retain(|v| alive(v.until, now));
        self.signs.retain(|v| alive(v.until, now));
    }
}

impl Tui {
    pub(super) fn retry_if(&self, pending: bool) {
        if !pending || self.retry.get().is_some() {
            return;
        }
        // The provider exposes no wake time. Preserve an earlier deadline
        // when another wake lets us ask during the same pause.
        let due = self.chrome.now(&self.ctx()).map(|now| {
            self.earliest
                .filter(|&until| until > now)
                .unwrap_or_else(|| now.saturating_add(8_000_000))
        });
        self.retry.set(Some(due));
    }

    pub(super) fn retry_wait(&self, maximum: u64) -> Result<u64, Error> {
        let Some(due) = self.retry.get().transpose()? else {
            return Ok(maximum);
        };
        let now = self.chrome.now(&self.ctx())?;
        Ok(maximum.min(due.saturating_sub(now).div_ceil(1_000_000)))
    }

    pub(super) fn presentation(
        &self,
        cols: u16,
        size: (usize, usize),
        range: (usize, usize),
        signs: (usize, usize),
        folds: crate::folds::Snapshot,
        prepared: &mut Vec<crate::rows::Row>,
    ) -> Result<Snapshot, Error> {
        let laid = self.laid.as_ref().ok_or(Error::Gone)?;
        let key = Key {
            view: self.pane.shown.clone().ok_or(Error::Gone)?,
            text: laid.text.clone(),
            generation: laid.generation,
            origin: self.origin(),
            source: laid.source.map(|(rd, _)| rd),
            providers: laid.looks.iter().map(|(rd, _)| *rd).collect(),
            options: self.pane.options.values.clone(),
            columns: self.pane.options.show_columns,
            size,
            range,
            folds: folds.clone(),
        };
        if self.expiring
            && let Some(snapshot) = self.pane.presentation.borrow().as_ref()
            && snapshot.key.same(&key)
        {
            self.concealed_facts(
                cols,
                size,
                range,
                &folds,
                &snapshot.runs,
                prepared,
            );
            return Ok(snapshot.clone());
        }
        let bytes = self.pane.layout.token_bytes();
        let token_range = crate::token_range(self.text(), &bytes);
        let (tokens, settled) =
            self.timed(Timed::Tokens, || self.tokens(&bytes));
        let bytes = [range];
        let (mut answers, resume) = self.last_answers(&key);
        let end = signs.1
            - usize::from(
                signs.1 > signs.0
                    && self.text().as_bytes()[signs.1 - 1] == b'\n',
            );
        let runs = self.looks((signs.0, end), &mut answers, resume);
        self.concealed_facts(cols, size, range, &folds, &runs, prepared);
        let mut snapshot = Snapshot {
            key,
            answers,
            runs,
            lines: self.lines(&bytes),
            signs: self.signs(signs),
            tokens,
            token_range: settled.then_some(token_range),
            folds,
        };
        if snapshot.deadline().is_some() {
            // The refreshed and expired looks can change row concealment.
            prepared.clear();
            snapshot.runs = self.looks(range, &mut snapshot.answers, false);
            snapshot.tokens =
                self.timed(Timed::Tokens, || self.tokens(&bytes)).0;
            snapshot.token_range =
                Some(crate::token_range(self.text(), &bytes));
            snapshot.expire(self.chrome.now(&self.ctx())?);
        }
        self.pane.presentation.replace(Some(snapshot.clone()));
        Ok(snapshot)
    }

    fn concealed_facts(
        &self,
        cols: u16,
        size: (usize, usize),
        range: (usize, usize),
        folds: &crate::folds::Snapshot,
        runs: &[looks::Look],
        prepared: &mut Vec<crate::rows::Row>,
    ) {
        let hidden: Vec<_> = runs
            .iter()
            .filter(|run| {
                self.theme.values.look(run.style) & reovim_sdk::look::HIDDEN
                    != 0
            })
            .map(|run| (crate::at_of(run.from), crate::at_of(run.to)))
            .collect();
        if !hidden.is_empty() {
            *prepared = self.prepare_facts(cols, size, range, folds, hidden);
        }
    }

    pub(super) fn fold_snapshot(
        &self,
    ) -> Result<crate::folds::Snapshot, Error> {
        if self.expiring
            && let Some(snapshot) = self.pane.presentation.borrow().as_ref()
        {
            return Ok(snapshot.folds.clone());
        }
        let laid = self.laid.as_ref().ok_or(Error::Gone)?;
        let head =
            if laid.history { laid.head } else { laid.generation.unwrap_or(0) };
        let snapshot = crate::folds::read(
            &self.ctx(),
            self.pane.window,
            laid.rd,
            head,
            laid.utf8.then_some(laid.text.as_str()),
        )?;
        self.retry_if(snapshot.pending);
        Ok(snapshot)
    }

    pub(super) fn folds_changed(&self, events: &[Event]) -> bool {
        self.panes
            .values()
            .chain(core::iter::once(&self.pane))
            .any(|pane| fold_event(pane, events))
    }

    fn presentation_deadline(&self) -> Option<u64> {
        self.panes
            .values()
            .chain(core::iter::once(&self.pane))
            .filter_map(|pane| {
                pane.presentation.borrow().as_ref().and_then(Snapshot::deadline)
            })
            .min()
    }

    pub(super) fn presentation_wait(&self, maximum: u64) -> Result<u64, Error> {
        let Some(until) = self.presentation_deadline() else {
            return Ok(maximum);
        };
        let now = self.chrome.now(&self.ctx())?;
        Ok(maximum.min(until.saturating_sub(now).div_ceil(1_000_000)))
    }

    pub(super) fn expired(&mut self) -> Result<bool, Error> {
        let Some(until) = self.presentation_deadline() else {
            return Ok(false);
        };
        let now = self.chrome.now(&self.ctx())?;
        if now < until {
            return Ok(false);
        }
        let (events, _) = self.host.events(self.cursor);
        let changed = self
            .panes
            .values()
            .chain(core::iter::once(&self.pane))
            .any(|pane| pane_changed(pane, &events, &self.dirty))
            || events.iter().any(|event| event.rd == self.theme.rd);
        self.expire_panes(now, changed);
        if changed {
            return Ok(false);
        }
        self.local_presentation(true);
        self.expiring = true;
        Ok(true)
    }

    pub(super) fn local_presentation(&self, local: bool) {
        for pane in self.panes.values().chain(core::iter::once(&self.pane)) {
            pane.layout.local.set(local);
        }
    }

    fn expire_panes(&self, now: u64, changed: bool) {
        for pane in self.panes.values().chain(core::iter::once(&self.pane)) {
            expire_pane(pane, now, changed);
        }
    }
}

pub const fn alive(until: u64, now: u64) -> bool {
    until == 0 || now < until
}

pub fn now(ctx: &dyn Calls) -> Result<u64, Error> {
    let clock = cell::resolve(ctx, ROOT, "/self/dev/clock")?;
    decode(&ops::bytes(ctx, clock)?)
}

fn expire_pane(pane: &Pane, now: u64, changed: bool) {
    let mut held = pane.presentation.borrow_mut();
    if changed {
        held.take();
    } else if let Some(snapshot) = held.as_mut() {
        snapshot.expire(now);
    }
}

pub fn pane_changed(
    pane: &Pane,
    events: &[Event],
    dirty: &crate::BTreeSet<Rd>,
) -> bool {
    pane.presentation.borrow().as_ref().is_some_and(|snapshot| {
        snapshot.key.changed(events, pane)
            || dirty.contains(&snapshot.key.view.over)
    })
}

fn fold_event(pane: &Pane, events: &[Event]) -> bool {
    let mut held = pane.presentation.borrow_mut();
    let Some(snapshot) = held.as_ref() else { return false };
    let changed = events.iter().any(|event| event.rd == snapshot.folds.source);
    if changed {
        held.take();
    }
    changed
}

impl Tui {
    /// Whether a frame has been laid out.
    pub(super) fn drawn(&self) -> bool {
        self.last_screen.borrow().is_some()
    }

    pub(super) fn fold_pending_frame(
        &self,
        error: Error,
        cols: u16,
        rows: u16,
    ) -> Result<crate::Frame, Error> {
        if !matches!(error, Error::Busy | Error::Stale)
            || !self.fold_preparing()?
        {
            return Err(error);
        }
        self.retry_if(true);
        let mut frame = self.last_screen.borrow().as_ref().map_or_else(
            || crate::Frame {
                status: "Loading".into(),
                ..crate::Frame::default()
            },
            held_frame,
        );
        clip_frame(&mut frame, cols, rows);
        self.chrome.compose(&mut frame, cols, rows, &self.theme.values);
        Ok(frame)
    }

    pub(super) fn previous_frame(&self, cols: u16, rows: u16) -> crate::Frame {
        let mut frame = self
            .last_screen
            .borrow()
            .as_ref()
            .map(held_frame)
            .unwrap_or_default();
        clip_frame(&mut frame, cols, rows);
        frame
    }

    fn fold_preparing(&self) -> Result<bool, Error> {
        let windows = core::iter::once(self.pane.window)
            .chain(self.panes.values().map(|pane| pane.window));
        preparing_windows(&self.ctx(), windows)
    }
}

fn clip_frame(frame: &mut crate::Frame, cols: u16, rows: u16) {
    let height = usize::from(rows.max(1));
    frame.lines.truncate(height);
    frame.runs.truncate(height);
    for (text, runs) in frame.lines.iter_mut().zip(&mut frame.runs) {
        *text = crate::shown(text, usize::from(cols));
        let end = text.len() as u64;
        runs.retain_mut(|run| {
            run.to = run.to.min(end);
            run.from < run.to
        });
    }
    frame.status = crate::shown(&frame.status, usize::from(cols));
    frame.cursor.0 = frame.cursor.0.min(rows.saturating_sub(1));
    frame.cursor.1 = frame.cursor.1.min(cols.saturating_sub(1));
}

fn held_frame(screen: &display::Screen) -> crate::Frame {
    crate::Frame {
        lines: screen.lines.iter().map(|line| line.text.clone()).collect(),
        runs: screen.lines.iter().map(|line| line.runs.clone()).collect(),
        status: screen.status.clone(),
        shape: screen.shape,
        cursor: (
            crate::cell(crate::at_of(screen.row)),
            crate::cell(reovim_client_api::column(screen)),
        ),
    }
}

fn preparing_windows(
    ctx: &dyn Calls,
    windows: impl Iterator<Item = Rd>,
) -> Result<bool, Error> {
    for window in windows {
        if crate::folds::preparing(ctx, window)? {
            return Ok(true);
        }
    }
    Ok(false)
}
