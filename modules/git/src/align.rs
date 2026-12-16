//! Sliced Myers shortest edit paths, with a bounded retained trace.

use alloc::vec::Vec;
use reovim_kernel_interface::Error;

use crate::{
    lines::{Lines, TRACE},
    memory::Held,
};

const WORK: usize = 1 << 24;
const CELLS: usize = TRACE / 2 / core::mem::size_of::<usize>();

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Edit {
    Equal,
    Delete,
    Insert,
}

pub struct Align {
    trace: Vec<usize>,
    d: usize,
    i: usize,
    x: usize,
    y: usize,
    compared: usize,
    started: bool,
    work: usize,
    back: bool,
    pub(super) edits: Vec<Edit>,
}

impl Align {
    pub(super) const fn new() -> Self {
        Self {
            trace: Vec::new(),
            d: 0,
            i: 0,
            x: 0,
            y: 0,
            compared: 0,
            started: false,
            work: 0,
            back: false,
            edits: Vec::new(),
        }
    }

    pub(super) fn step(
        &mut self,
        old: (&[u8], &Lines),
        new: (&[u8], &Lines),
        budget: &mut usize,
        held: &mut Held,
    ) -> Result<bool, Error> {
        if self.back {
            return reverse(self, old.1, new.1, budget, held);
        }
        forward(self, old, new, budget, held)
    }

    fn spend(
        &mut self,
        budget: &mut usize,
        amount: usize,
    ) -> Result<(), Error> {
        *budget -= amount;
        self.work += amount;
        (self.work <= WORK).then_some(()).ok_or(Error::NoSpace)
    }

    fn begin(&mut self) -> Result<(), Error> {
        self.x = self.start_x();
        self.y = if self.i * 2 <= self.d {
            self.x.checked_add(self.d - self.i * 2)
        } else {
            self.x.checked_sub(self.i * 2 - self.d)
        }
        .ok_or(Error::Invalid)?;
        self.compared = 0;
        self.started = true;
        Ok(())
    }

    fn start_x(&self) -> usize {
        if self.d == 0 {
            return 0;
        }
        let previous = self.previous_row();
        if insertion(previous, self.d, self.i) {
            previous[self.i]
        } else {
            previous[self.i - 1] + 1
        }
    }

    fn previous_row(&self) -> &[usize] {
        // Rows have lengths 1, 2, ..., d. Both walks need row d - 1.
        let start = self.d * (self.d - 1) / 2;
        &self.trace[start..start + self.d]
    }

    fn next(&mut self, held: &mut Held) -> Result<(), Error> {
        if self.i == 0 {
            held.bounded(&mut self.trace, self.d + 1, CELLS)?;
        }
        self.trace.push(self.x);
        self.i += 1;
        if self.i <= self.d {
            return Ok(());
        }
        self.d += 1;
        self.i = 0;
        if self.trace.len() + self.d + 1 > CELLS {
            return Err(Error::NoSpace);
        }
        Ok(())
    }

    fn reverse_edit(&mut self) -> Result<Edit, Error> {
        let (x, y, insert) = self.previous()?;
        if self.x > x && self.y > y {
            self.x -= 1;
            self.y -= 1;
            return Ok(Edit::Equal);
        }
        self.d -= 1;
        self.y -= usize::from(insert);
        self.x -= usize::from(!insert);
        Ok(if insert { Edit::Insert } else { Edit::Delete })
    }

    fn previous(&self) -> Result<(usize, usize, bool), Error> {
        if self.d == 0 {
            return Ok((0, 0, false));
        }
        let index = self
            .x
            .checked_add(self.d)
            .and_then(|n| n.checked_sub(self.y))
            .ok_or(Error::Invalid)?
            / 2;
        let previous = self.previous_row();
        let insert = insertion(previous, self.d, index);
        let i = if insert { index } else { index - 1 };
        let x = *previous.get(i).ok_or(Error::Invalid)?;
        let d = self.d - 1;
        let y = if i * 2 <= d {
            x.checked_add(d - i * 2)
        } else {
            x.checked_sub(i * 2 - d)
        }
        .ok_or(Error::Invalid)?;
        Ok((x, y, insert))
    }
}

const fn insertion(previous: &[usize], d: usize, i: usize) -> bool {
    i == 0 || (i < d && previous[i - 1] < previous[i])
}

fn forward(
    this: &mut Align,
    old: (&[u8], &Lines),
    new: (&[u8], &Lines),
    budget: &mut usize,
    held: &mut Held,
) -> Result<bool, Error> {
    while *budget > 0 {
        this.spend(budget, 1)?;
        if !this.started {
            this.begin()?;
        }
        if !snake(this, old, new, budget)? {
            return Ok(false);
        }
        this.started = false;
        if this.x == old.1.items.len() && this.y == new.1.items.len() {
            this.back = true;
            return Ok(false);
        }
        this.next(held)?;
    }
    Ok(false)
}

fn reverse(
    this: &mut Align,
    old: &Lines,
    new: &Lines,
    budget: &mut usize,
    held: &mut Held,
) -> Result<bool, Error> {
    while *budget > 0 && (this.x != 0 || this.y != 0) {
        let edit = this.reverse_edit()?;
        if this.edits.len() >= old.items.len() + new.items.len() {
            return Err(Error::Invalid);
        }
        held.vector(&mut this.edits, 1)?;
        this.edits.push(edit);
        this.spend(budget, 1)?;
    }
    let done = this.x == 0 && this.y == 0;
    if done {
        held.discard(&mut this.trace);
    }
    Ok(done)
}

fn snake(
    this: &mut Align,
    old: (&[u8], &Lines),
    new: (&[u8], &Lines),
    budget: &mut usize,
) -> Result<bool, Error> {
    while this.x < old.1.items.len() && this.y < new.1.items.len() {
        let a = old.1.items[this.x];
        let b = new.1.items[this.y];
        if a.hash != b.hash || a.end - a.start != b.end - b.start {
            return Ok(true);
        }
        let left = a.end - a.start - this.compared;
        let take = left.min(*budget);
        if take == 0 {
            return Ok(false);
        }
        let a = a.start + this.compared;
        let b = b.start + this.compared;
        this.spend(budget, take)?;
        if old.0[a..a + take] != new.0[b..b + take] {
            return Ok(true);
        }
        this.compared += take;
        if take == left {
            this.x += 1;
            this.y += 1;
            this.compared = 0;
        }
    }
    Ok(true)
}
