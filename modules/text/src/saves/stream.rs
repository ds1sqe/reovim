//! One captured revision feeds a bounded amount per completion pump.

use alloc::vec::Vec;
use reovim_kernel_interface::{Calls, Error, Handle, Rd};
use reovim_sdk::{ops, store};

use crate::{Text, pieces::Pieces};

pub struct Stream {
    pieces: Pieces,
    at: u64,
    pending: Option<Vec<u8>>,
    pub(super) sealed: bool,
    pub charge: usize,
}

impl Stream {
    pub fn new(pieces: &Pieces) -> Self {
        Self {
            pieces: pieces.clone(),
            at: 0,
            pending: None,
            sealed: false,
            charge: Self::cost(pieces),
        }
    }

    pub const fn cost(pieces: &Pieces) -> usize {
        pieces.snapshot_cost() + 65_536 + core::mem::size_of::<Self>()
    }

    pub const fn len(&self) -> u64 {
        self.pieces.len()
    }

    /// Every byte is staged and the next step installs them.
    pub const fn sealing(&self) -> bool {
        !self.sealed && self.at == self.len()
    }

    pub fn pump(
        &mut self,
        text: &Text,
        ctx: &dyn Calls,
        buffer: Rd,
        held: Handle,
    ) -> Result<(), Error> {
        if self.sealed {
            return Ok(());
        }
        if self.at == self.len() {
            text.validate_input(ctx, buffer)?;
            return self.seal(ctx, held);
        }
        if self.pending.is_none() {
            self.pending = Some(self.read(text, ctx, buffer)?);
        }
        let bytes = self.pending.as_ref().ok_or(Error::Invalid)?;
        let expected =
            u32::try_from(bytes.len()).map_err(|_| Error::NoSpace)?;
        match ops::write(ctx, held, self.at, bytes.clone()) {
            Ok(count) if count == expected => {
                self.at += u64::from(count);
                self.pending = None;
                Ok(())
            }
            Ok(_) => Err(Error::Invalid),
            Err(Error::Busy) => Ok(()),
            Err(error) => Err(error),
        }
    }

    fn seal(&mut self, mut ctx: &dyn Calls, held: Handle) -> Result<(), Error> {
        match store::staged::Call(&mut ctx, held).seal() {
            Ok(()) => {
                self.sealed = true;
                Ok(())
            }
            Err(Error::Busy) => Ok(()),
            Err(error) => Err(error),
        }
    }

    fn read(
        &self,
        text: &Text,
        ctx: &dyn Calls,
        buffer: Rd,
    ) -> Result<Vec<u8>, Error> {
        let len = usize::try_from((self.len() - self.at).min(65_536))
            .map_err(|_| Error::NoSpace)?;
        let mut inputs =
            text.resident.try_borrow_mut().map_err(|_| Error::Busy)?;
        let Some(input) = inputs.get_mut(&buffer) else {
            return self.pieces.read(self.at, len, |_, _| Err(Error::Gone));
        };
        input.validate(ctx)?;
        let bytes = self
            .pieces
            .read(self.at, len, |at, len| input.read(ctx, at, len))?;
        input.validate(ctx)?;
        Ok(bytes)
    }
}
