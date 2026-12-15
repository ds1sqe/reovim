//! Overflow retains one anchor and scans only the touched byte interval.

use reovim_text_api::{bytes, text};

use super::{Error, Rc, String, Vec};

const SLICE: usize = 64 * 1024;

#[derive(Clone)]
pub(in crate::buffers) struct Working {
    anchor: Rc<Vec<u8>>,
    from: usize,
    old_end: usize,
    new_end: usize,
    pub(in crate::buffers) overflow: bool,
}

impl Working {
    pub(in crate::buffers) fn replacement(
        anchor: Vec<u8>,
        target: &[u8],
    ) -> Result<Self, Error> {
        // A raw write cannot span two revisions and still undo in one step.
        if anchor.len().max(target.len()) > SLICE
            && (core::str::from_utf8(&anchor).is_err()
                || core::str::from_utf8(target).is_err())
        {
            return Err(Error::NoSpace);
        }
        let old_end = anchor.len();
        Ok(Self {
            anchor: Rc::new(anchor),
            from: 0,
            old_end,
            new_end: target.len(),
            overflow: true,
        })
    }

    pub(in crate::buffers) fn edits(
        &self,
        target: Rc<Vec<u8>>,
    ) -> Result<Vec<text::Edit>, Error> {
        let mut composer = self.clone().compose(target, false);
        while !composer.turn()? {}
        match composer.writes.pop() {
            Some(Write::Text(edits)) if composer.writes.is_empty() => Ok(edits),
            _ => Err(Error::NoSpace),
        }
    }

    pub(in crate::buffers) const fn new(
        anchor: Rc<Vec<u8>>,
        at: usize,
    ) -> Self {
        Self { anchor, from: at, old_end: at, new_end: at, overflow: false }
    }

    pub(in crate::buffers) fn edit(
        &mut self,
        at: u64,
        len: u64,
        n: usize,
    ) -> Result<(), Error> {
        let at = usize::try_from(at).map_err(|_| Error::Invalid)?;
        let len = usize::try_from(len).map_err(|_| Error::Invalid)?;
        let end = at.checked_add(len).ok_or(Error::Invalid)?;
        self.from = self.from.min(at);
        self.old_end = self
            .old_end
            .checked_add(end.saturating_sub(self.new_end))
            .ok_or(Error::NoSpace)?;
        self.new_end = self
            .new_end
            .max(end)
            .checked_sub(len)
            .and_then(|end| end.checked_add(n))
            .ok_or(Error::NoSpace)?;
        Ok(())
    }

    pub(in crate::buffers) fn anchor(&self) -> Option<&Rc<Vec<u8>>> {
        self.overflow.then_some(&self.anchor)
    }

    pub(in crate::buffers) fn credit(&self) -> Result<usize, Error> {
        if !self.overflow {
            return Ok(0);
        }
        let inserted = self.new_end - self.from;
        let removed = self.old_end - self.from;
        let steps = inserted.max(removed).div_ceil(SLICE).max(1);
        let metadata = steps
            .checked_mul(
                core::mem::size_of::<Write>()
                    + 2 * (core::mem::size_of::<reovim_text_api::history::Node>(
                    ) + 7),
            )
            .ok_or(Error::NoSpace)?;
        inserted.checked_add(metadata).ok_or(Error::NoSpace)
    }

    pub(in crate::buffers) const fn compose(
        self,
        target: Rc<Vec<u8>>,
        raw: bool,
    ) -> Composer {
        Composer {
            working: self,
            target,
            stage: Scan::Old(0),
            raw,
            writes: Vec::new(),
        }
    }
}

pub(in crate::buffers) enum Write {
    Text(Vec<text::Edit>),
    Raw(bytes::Edit),
}

enum Scan {
    Old(usize),
    New(usize),
    Text(usize),
    Raw(usize),
    Done,
}

pub(in crate::buffers) struct Composer {
    working: Working,
    target: Rc<Vec<u8>>,
    stage: Scan,
    writes: Vec<Write>,
    raw: bool,
}

impl Composer {
    /// One bounded scan or one copied slice, even for a large dirty region.
    pub(in crate::buffers) fn turn(&mut self) -> Result<bool, Error> {
        let w = &self.working;
        match self.stage {
            Scan::Old(at) => {
                self.stage = match valid(&w.anchor[w.from..w.old_end], at) {
                    Some(end) if end == w.old_end - w.from => Scan::New(0),
                    Some(end) => Scan::Old(end),
                    None => self.raw_stage()?,
                };
            }
            Scan::New(at) => {
                self.stage = match valid(&self.target[w.from..w.new_end], at) {
                    Some(end) if end == w.new_end - w.from => Scan::Text(0),
                    Some(end) => Scan::New(end),
                    None => self.raw_stage()?,
                };
            }
            Scan::Text(at) => self.text(at)?,
            Scan::Raw(at) => self.raw(at),
            Scan::Done => return Ok(true),
        }
        Ok(matches!(self.stage, Scan::Done))
    }

    const fn raw_stage(&self) -> Result<Scan, Error> {
        if !self.raw {
            return Err(Error::Unsupported);
        }
        Ok(Scan::Raw(0))
    }

    fn text(&mut self, at: usize) -> Result<(), Error> {
        let w = &self.working;
        let bytes = &self.target[w.from..w.new_end];
        let mut end = bytes.len().min(at + SLICE);
        while end < bytes.len() && bytes[end] & 0xc0 == 0x80 {
            end -= 1;
        }
        let text = core::str::from_utf8(&bytes[at..end])
            .map_err(|_| Error::Invalid)?;
        // Leave room for wire framing within the 16 MiB request bound.
        let last = self.writes.last();
        let new = !matches!(last, Some(Write::Text(v)) if v.len() < 255);
        if new {
            self.writes.push(Write::Text(Vec::new()));
        }
        let Some(Write::Text(edits)) = self.writes.last_mut() else {
            unreachable!()
        };
        edits.push(text::Edit {
            at: (w.from + at) as u64,
            len: if at == 0 { (w.old_end - w.from) as u64 } else { 0 },
            text: String::from(text),
        });
        self.stage =
            if end == bytes.len() { Scan::Done } else { Scan::Text(end) };
        Ok(())
    }

    fn raw(&mut self, at: usize) {
        let w = &self.working;
        let removed = w.old_end - w.from;
        let inserted = w.new_end - w.from;
        let end = inserted.min(at + SLICE);
        let from = inserted.min(at);
        self.writes.push(Write::Raw(bytes::Edit {
            at: (w.from + from) as u64,
            len: removed.saturating_sub(at).min(SLICE) as u64,
            bytes: self.target[w.from + from..w.from + end].to_vec(),
        }));
        let next = at + SLICE;
        self.stage = if next >= removed.max(inserted) {
            Scan::Done
        } else {
            Scan::Raw(next)
        };
    }

    pub(super) fn image(&self) -> Image {
        Image {
            anchor: self.working.anchor.clone(),
            target: self.target.clone(),
            from: self.working.from,
            old_end: self.working.old_end,
            new_end: self.working.new_end,
            removed: 0,
            inserted: 0,
        }
    }

    pub(in crate::buffers) fn take(&mut self) -> Vec<Write> {
        core::mem::take(&mut self.writes)
    }
}

fn valid(bytes: &[u8], at: usize) -> Option<usize> {
    let end = bytes.len().min(at + SLICE);
    match core::str::from_utf8(&bytes[at..end]) {
        Ok(_) => Some(end),
        Err(error) if error.error_len().is_none() && end < bytes.len() => {
            Some(at + error.valid_up_to())
        }
        Err(_) => None,
    }
}

pub(super) struct Image {
    anchor: Rc<Vec<u8>>,
    target: Rc<Vec<u8>>,
    from: usize,
    old_end: usize,
    new_end: usize,
    removed: usize,
    inserted: usize,
}

impl Image {
    pub(super) const fn anchor(&self) -> &Rc<Vec<u8>> {
        &self.anchor
    }

    pub(super) const fn accepted(&mut self, removed: usize, inserted: usize) {
        self.removed += removed;
        self.inserted += inserted;
    }

    pub(super) fn matches(
        &self,
        at: usize,
        bytes: &[u8],
        removed: usize,
        inserted: usize,
    ) -> bool {
        let removed = self.removed + removed;
        let inserted = self.inserted + inserted;
        if removed > self.old_end - self.from
            || inserted > self.new_end - self.from
        {
            return false;
        }
        let parts = [
            &self.anchor[..self.from],
            &self.target[self.from..self.from + inserted],
            &self.anchor[self.from + removed..],
        ];
        let length = parts.iter().map(|part| part.len()).sum::<usize>();
        if bytes.is_empty() {
            return at == length;
        }
        let Some(end) =
            at.checked_add(bytes.len()).filter(|end| *end <= length)
        else {
            return false;
        };
        let mut offset = 0;
        parts.into_iter().all(|part| {
            let matches = matches_part(part, offset, at, end, bytes);
            offset += part.len();
            matches
        })
    }
}

fn matches_part(
    part: &[u8],
    offset: usize,
    at: usize,
    end: usize,
    bytes: &[u8],
) -> bool {
    let start = at.max(offset);
    let stop = end.min(offset + part.len());
    start >= stop
        || part[start - offset..stop - offset] == bytes[start - at..stop - at]
}

use super::{Flush, Part, Stage, history};

impl Flush {
    pub(super) fn compose_turn(&mut self) -> Result<bool, Error> {
        let Some(composer) = self.composer.as_mut() else { return Ok(false) };
        if !composer.turn()? {
            return Ok(true);
        }
        let count = self
            .base_len
            .checked_add(composer.writes.len())
            .ok_or(Error::NoSpace)?;
        if count > 4096 {
            return Err(Error::NoSpace);
        }
        let writes = composer.take();
        let mut tree = self.predicted.clone();
        tree.nodes.truncate(self.base_len);
        tree.head = self.expected;
        for id in self.base_len + 1..=count {
            tree.nodes.push(history::Node {
                id: id as u64,
                parent: tree.head,
                label: String::from("replace"),
            });
            tree.head = id as u64;
        }
        self.predicted = tree;
        self.steps = writes.into();
        self.composer = None;
        let first = self.steps.pop_front().ok_or(Error::Invalid)?;
        self.load_write(first);
        self.stage = Stage::Submit;
        Ok(true)
    }

    fn load_write(&mut self, write: Write) {
        self.edits.clear();
        self.raw = None;
        match write {
            Write::Text(edits) => self.edits = edits,
            Write::Raw(edit) => self.raw = Some(edit),
        }
    }

    pub(super) fn step_head(&self) -> Result<u64, Error> {
        self.predicted
            .nodes
            .get(self.base_len + self.completed)
            .map(|node| node.id)
            .ok_or(Error::Invalid)
    }

    pub(super) fn step_tree(&self) -> history::Tree {
        let mut tree = self.predicted.clone();
        tree.nodes.truncate(self.base_len + self.completed + 1);
        tree.head = tree.nodes.last().map_or(self.expected, |node| node.id);
        tree
    }

    fn sizes(&self) -> Result<(usize, usize), Error> {
        if let Some(edit) = &self.raw {
            return Ok((
                usize::try_from(edit.len).map_err(|_| Error::Invalid)?,
                edit.bytes.len(),
            ));
        }
        self.edits.iter().try_fold(
            (0_usize, 0_usize),
            |(removed, inserted), edit| {
                let len =
                    usize::try_from(edit.len).map_err(|_| Error::Invalid)?;
                let removed = removed.checked_add(len).ok_or(Error::NoSpace)?;
                let inserted = inserted
                    .checked_add(edit.text.len())
                    .ok_or(Error::NoSpace)?;
                Ok((removed, inserted))
            },
        )
    }

    pub(super) fn accept_image(&mut self) -> Result<(), Error> {
        let (removed, inserted) = self.sizes()?;
        if let Some(image) = self.image.as_mut() {
            image.accepted(removed, inserted);
        }
        Ok(())
    }

    pub(super) fn next_step(&mut self) -> Result<bool, Error> {
        let Some(write) = self.steps.pop_front() else { return Ok(false) };
        self.expected = self.step_head()?;
        self.completed += 1;
        self.load_write(write);
        self.part = Part::Send;
        self.stage = Stage::Submit;
        self.receipt = None;
        self.cancelled = false;
        self.resolved = false;
        Ok(true)
    }

    pub(super) fn image_matches(
        &self,
        at: usize,
        bytes: &[u8],
    ) -> Result<Option<bool>, Error> {
        let (removed, inserted) = self.sizes()?;
        Ok(self
            .image
            .as_ref()
            .map(|image| image.matches(at, bytes, removed, inserted)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;
    use reovim_kernel_interface::spliced;

    #[test]
    fn a_small_dirty_interval_does_not_scan_the_large_unchanged_buffer() {
        let anchor = Rc::new(vec![b'.'; 4 * 1024 * 1024]);
        let at = 2 * 1024 * 1024;
        let mut target = anchor.as_ref().clone();
        target.splice(at..=at, "λ".bytes());
        let target = Rc::new(target);
        let mut working = Working::new(anchor.clone(), at);
        working.edit(at as u64, 1, "λ".len()).unwrap();
        let mut composer = working.compose(target.clone(), true);
        assert!(!composer.turn().unwrap());
        assert!(!composer.turn().unwrap());
        assert!(composer.turn().unwrap());
        let writes = composer.take();
        let actual = apply(anchor.as_ref().clone(), writes);
        assert_eq!(actual, *target);
    }

    #[test]
    fn utf8_scalar_at_a_slice_boundary_survives_composition() {
        let anchor = Rc::new(vec![b'.'; SLICE + 12]);
        let mut inserted = "a".repeat(SLICE - 1);
        inserted.push_str("λyz");
        let target = Rc::new(inserted.as_bytes().to_vec());
        let mut working = Working::new(anchor.clone(), 0);
        working.edit(0, anchor.len() as u64, inserted.len()).unwrap();
        let mut composer = working.compose(target.clone(), true);
        let done = (0..8).any(|_| composer.turn().unwrap());
        assert!(done);
        let writes = composer.take();
        assert!(matches!(&writes[..], [Write::Text(_)]));
        assert_eq!(apply(anchor.as_ref().clone(), writes), *target);
    }

    fn apply(mut bytes: Vec<u8>, writes: Vec<Write>) -> Vec<u8> {
        for write in writes {
            bytes = apply_write(bytes, write);
        }
        bytes
    }

    fn apply_write(bytes: Vec<u8>, write: Write) -> Vec<u8> {
        match write {
            Write::Text(edits) => apply_text(bytes, edits),
            Write::Raw(edit) => {
                spliced(&bytes, edit.at, edit.len, &edit.bytes).unwrap()
            }
        }
    }

    fn apply_text(mut bytes: Vec<u8>, edits: Vec<text::Edit>) -> Vec<u8> {
        for edit in edits {
            bytes = spliced(&bytes, edit.at, edit.len, edit.text.as_bytes())
                .unwrap();
        }
        bytes
    }
}
