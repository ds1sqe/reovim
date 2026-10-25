//! Source leases own native descriptors; cookies count only READ holders.

use alloc::collections::BTreeMap;

use reovim_host::fs::{Source, SourceError};
use reovim_kernel_interface::{Calls, DriverId, Error, Flags, Rd, Rights};
use reovim_sdk::source;

use crate::{Fs, map};

const MAX_LEASES: usize = 64;

struct Lease {
    source: Source,
    readers: usize,
}

#[derive(Default)]
pub struct Sources {
    leases: BTreeMap<Rd, Lease>,
    handles: BTreeMap<u64, (Rd, bool)>,
    cookie: u64,
    pub(super) home: Option<Rd>,
}

const fn failure(error: SourceError) -> Error {
    match error {
        SourceError::Stale => Error::Stale,
        SourceError::Host(error) => map(error),
    }
}

impl Sources {
    pub fn rd(&self, cookie: u64) -> Result<Rd, Error> {
        self.handles.get(&cookie).map(|held| held.0).ok_or(Error::Closed)
    }

    pub fn open(&mut self, rd: Rd, rights: Rights) -> Result<u64, Error> {
        let cookie = self.cookie.checked_add(1).ok_or(Error::NoSpace)?;
        let reader = rights.contains(Rights::READ);
        if let Some(lease) = self.leases.get_mut(&rd) {
            lease.readers += usize::from(reader);
        }
        self.cookie = cookie;
        self.handles.insert(cookie, (rd, reader));
        Ok(cookie)
    }

    pub fn read(
        &mut self,
        rd: Rd,
        at: u64,
        len: usize,
    ) -> Option<Result<alloc::vec::Vec<u8>, Error>> {
        let lease = self.leases.get_mut(&rd)?;
        let result = if len > 65_536 {
            Err(Error::NoSpace)
        } else {
            lease.source.read(at, len).map_err(failure)
        };
        Some(result)
    }

    pub fn close(&mut self, cookie: u64) -> Result<(Rd, bool), Error> {
        let (rd, reader) = self.handles.remove(&cookie).ok_or(Error::Closed)?;
        let retire = self.leases.get_mut(&rd).is_some_and(|lease| {
            lease.readers -= usize::from(reader);
            reader && lease.readers == 0
        });
        if retire {
            self.leases.remove(&rd);
        }
        Ok((rd, retire))
    }
}

impl source::Api for Fs {
    fn lease(&self, ctx: &dyn Calls, rd: Rd) -> Result<source::Lease, Error> {
        if self.sources.borrow().leases.len() >= MAX_LEASES {
            return Err(Error::NoSpace);
        }
        let path = self.check(ctx, rd)?;
        let source = Source::open(&path).map_err(failure)?;
        let length = source.len();
        let home = self.sources.borrow().home.ok_or(Error::Invalid)?;
        let over = ctx.register(DriverId(0), home, None)?;
        if let Err(error) = ctx.report(over, Flags::READ, &[]) {
            let _ = ctx.unregister(over);
            return Err(error);
        }
        self.sources
            .borrow_mut()
            .leases
            .insert(over, Lease { source, readers: 0 });
        Ok(source::Lease { over, length })
    }
}
