//! Bounded porcelain records and immutable raw-path sorted pages.

use super::{Failure, Held, Job, Phase, STEP, file, parse, patch};
use reovim_kernel_interface::Error;

impl Job {
    pub(super) fn status(&mut self, held: &mut Held) -> Result<(), Failure> {
        match self.phase {
            Phase::Status => self.status_command(held),
            Phase::ParseStatus => self.parse_status(held),
            Phase::Head => self.head(held),
            Phase::StatusPages => self.status_pages(held),
            _ => Err(Error::Invalid.into()),
        }
    }

    fn status_command(&mut self, held: &mut Held) -> Result<(), Failure> {
        let args: &[&[u8]] = &[
            b"status",
            b"--porcelain=v2",
            b"-z",
            b"--branch",
            b"--untracked-files=all",
        ];
        let Some(out) =
            self.command(args, parse::STATUS_BYTES, held, &[0], "GitFailed")?
        else {
            return Ok(());
        };
        self.raw = out;
        self.phase = Phase::ParseStatus;
        Ok(())
    }

    fn parse_status(&mut self, held: &mut Held) -> Result<(), Failure> {
        let mut budget = STEP;
        while self.cursor < self.raw.len() && budget > 0 {
            budget = budget.saturating_sub(self.status_record(held)?);
        }
        if self.cursor == self.raw.len() {
            self.status.finish()?;
            self.phase = Phase::Head;
            self.raw.clear();
        }
        Ok(())
    }

    fn status_record(&mut self, held: &mut Held) -> Result<usize, Failure> {
        let rest = &self.raw[self.cursor..];
        let error =
            if rest.len() >= 9000 { Error::NoSpace } else { Error::Invalid };
        let length =
            rest.iter().take(9000).position(|b| *b == 0).ok_or(error)?;
        let row = &rest[..length];
        held.claim(row.len() * 2 + 256)?;
        self.status.record(row)?;
        self.cursor += length + 1;
        Ok(length + 256)
    }

    fn head(&mut self, held: &mut Held) -> Result<(), Failure> {
        let args: &[&[u8]] = &[b"symbolic-ref", b"-q", b"HEAD"];
        let Some(out) = self.command(args, 1025, held, &[0, 1], "GitFailed")?
        else {
            return Ok(());
        };
        let reference = if out.is_empty() {
            out.as_slice()
        } else {
            out.strip_suffix(b"\n").ok_or(Error::Invalid)?
        };
        // Porcelain also uses this marker for a branch named `(detached)`.
        let ambiguous = self.status.head.reference.is_empty()
            && reference == b"refs/heads/(detached)";
        if reference != self.status.head.reference && !ambiguous {
            return Err(Error::Busy.into());
        }
        self.status.head.reference = reference.to_vec();
        self.start_text(held)?;
        self.phase = Phase::StatusPages;
        Ok(())
    }

    fn start_text(&mut self, held: &mut Held) -> Result<(), Error> {
        let reference = patch::quoted(b"", &self.status.head.reference);
        let oid = file::hex(&self.status.head.commit.bytes);
        let text = [b"HEAD ", reference.as_slice(), b" ", &oid, b"\n"].concat();
        held.vector(&mut self.text, text.len())?;
        self.text.extend(text);
        Ok(())
    }

    fn status_pages(&mut self, held: &mut Held) -> Result<(), Failure> {
        let mut budget = STEP;
        while budget > 0 && self.status_entry(held, &mut budget)? {}
        Ok(())
    }

    fn status_entry(
        &mut self,
        held: &mut Held,
        budget: &mut usize,
    ) -> Result<bool, Failure> {
        let Some((_, entry)) = self.status.entries.pop_first() else {
            self.phase = Phase::Done;
            return Ok(false);
        };
        let mut line = alloc::vec![entry.index, entry.worktree, b' '];
        line.extend(patch::quoted(b"", &entry.path));
        if !entry.original.is_empty() {
            line.extend(b" <- ");
            line.extend(patch::quoted(b"", &entry.original));
        }
        line.push(b'\n');
        if self.text.len().saturating_add(line.len()) > parse::STATUS_BYTES {
            return Err(Error::NoSpace.into());
        }
        held.vector(&mut self.text, line.len())?;
        held.vector(&mut self.entries, 1)?;
        self.status_fields = self
            .status_fields
            .checked_add(entry.path.capacity() + entry.original.capacity())
            .ok_or(Error::NoSpace)?;
        if self.status_retained() > parse::STATUS_BYTES {
            return Err(Error::NoSpace.into());
        }
        *budget = budget.saturating_sub(line.len() + 256);
        self.text.extend(line);
        self.entries.push(entry);
        Ok(true)
    }
    pub(super) const fn status_retained(&self) -> usize {
        self.status_fields
            + self.text.capacity()
            + self.entries.capacity()
                * core::mem::size_of::<crate::result::Entry>()
            + self.status.head.reference.capacity()
            + self.status.head.commit.bytes.capacity()
    }
}
