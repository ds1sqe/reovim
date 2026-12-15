//! Source leases own native descriptors; cookies count only READ holders.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;

use reovim_host::fs::{Source, SourceError};
use reovim_kernel_interface::{Calls, DriverId, Error, Flags, Rd, Rights};
use reovim_sdk::{source, source2};

use crate::{Fs, map};

const MAX_LEASES: usize = 64;

struct Lease {
    source: Source,
    readers: usize,
    owner: Owner,
}

#[derive(Clone, Copy)]
enum Owner {
    Legacy,
    // `Some` is provisional; first READ sets `None` for reader ownership.
    Issuer(Option<u64>),
}

pub enum Retirement {
    None,
    Legacy,
    Served,
}

pub struct Closed {
    pub rd: Rd,
    pub retirement: Retirement,
    pub link: bool,
    pub unused: Vec<Rd>,
}

#[derive(Default)]
pub struct Sources {
    leases: BTreeMap<Rd, Lease>,
    handles: BTreeMap<u64, (Rd, Rights)>,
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
        if let Some(lease) = self.leases.get_mut(&rd)
            && reader
        {
            lease.readers += 1;
            lease.owner = match lease.owner {
                Owner::Issuer(_) => Owner::Issuer(None),
                Owner::Legacy => Owner::Legacy,
            };
        }
        self.cookie = cookie;
        self.handles.insert(cookie, (rd, rights));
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

    pub fn close(&mut self, cookie: u64) -> Result<Closed, Error> {
        let (rd, rights) = self.handles.remove(&cookie).ok_or(Error::Closed)?;
        let reader = rights.contains(Rights::READ);
        let link = rights.contains(Rights::LINK);
        let retirement =
            self.leases.get_mut(&rd).map_or(Retirement::None, |lease| {
                lease.readers -= usize::from(reader);
                match (reader, lease.readers, lease.owner) {
                    (true, 0, Owner::Legacy) => Retirement::Legacy,
                    (true, 0, Owner::Issuer(_)) => Retirement::Served,
                    _ => Retirement::None,
                }
            });
        if !matches!(retirement, Retirement::None) {
            self.leases.remove(&rd);
        }
        let unused: Vec<_> = self.leases.iter().filter_map(|(over, lease)| {
            matches!(lease.owner, Owner::Issuer(Some(owner)) if owner == cookie)
                .then_some(*over)
        }).collect();
        for over in &unused {
            self.leases.remove(over);
        }
        Ok(Closed { rd, retirement, link, unused })
    }

    fn insert2(
        &mut self,
        over: Rd,
        source: Source,
        issuer: u64,
        rd: Rd,
    ) -> Result<(), Error> {
        if self.leases.len() >= MAX_LEASES {
            return Err(Error::NoSpace);
        }
        if !self.handles.get(&issuer).is_some_and(|(held, rights)| {
            *held == rd && rights.contains(Rights::READ)
        }) {
            return Err(Error::Closed);
        }
        self.leases.insert(
            over,
            Lease { source, readers: 0, owner: Owner::Issuer(Some(issuer)) },
        );
        Ok(())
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
            .insert(over, Lease { source, readers: 0, owner: Owner::Legacy });
        Ok(source::Lease { over, length })
    }
}

pub struct Issuing<'a> {
    pub fs: &'a Fs,
    pub cookie: u64,
}

impl source2::Api for Issuing<'_> {
    fn lease(&self, ctx: &dyn Calls, rd: Rd) -> Result<source2::Lease, Error> {
        self.fs.lease2(ctx, self.cookie, rd)
    }
}

impl Fs {
    fn lease2(
        &self,
        ctx: &dyn Calls,
        issuer: u64,
        rd: Rd,
    ) -> Result<source2::Lease, Error> {
        if self.sources.borrow().leases.len() >= MAX_LEASES {
            return Err(Error::NoSpace);
        }
        let path = self.check(ctx, rd)?;
        let source = Source::open(&path).map_err(failure)?;
        let length = source.len();
        let home = self.sources.borrow().home.ok_or(Error::Invalid)?;
        let over = ctx.register(DriverId(0), home, None)?;
        let inserted =
            self.sources.borrow_mut().insert2(over, source, issuer, rd);
        if let Err(error) = inserted {
            let _ = ctx.unregister(over);
            return Err(error);
        }
        if let Err(error) = ctx.report(over, Flags::READ, &[]) {
            self.sources.borrow_mut().leases.remove(&over);
            let _ = ctx.unregister(over);
            return Err(error);
        }
        Ok(source2::Lease { over, length })
    }
}

#[cfg(test)]
mod tests;
