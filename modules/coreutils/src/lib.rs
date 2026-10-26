#![no_std]
#![forbid(unsafe_code)]
//! Semantic commands under the nearest bin, plus owned directory streams.

extern crate alloc;

pub mod bins;
mod directory;
mod format;
mod values;

use alloc::rc::Rc;
use alloc::vec;
use alloc::vec::Vec;
use bins::{cat, grep, grep_dir, ls, stat, tree};
use reovim_kernel_interface::{
    Booted, Calls, Decl, Driver, DriverId, Error, Flags, Hash, Module, Rd,
    Reply, Rights,
};
use reovim_sdk::{cell, command_stream};

/// Typed value providers and their owned directory output observers.
pub struct Coreutils {
    apis: [(Decl, Hash); 6],
    streams: directory::Streams,
}

impl Default for Coreutils {
    fn default() -> Self {
        let decls = [
            stat::decl(),
            ls::decl(),
            tree::decl(),
            cat::decl(),
            grep::decl(),
            grep_dir::decl(),
        ];
        Self {
            apis: decls.map(|decl| {
                let hash = decl.hash();
                (decl, hash)
            }),
            streams: directory::Streams::default(),
        }
    }
}

/// Build coreutils without binding native processes or waiting.
#[must_use]
pub fn boot(_: &str) -> Booted {
    let it = Rc::new(Coreutils::default());
    Booted { module: it.clone(), drivers: vec![it] }
}

impl Module for Coreutils {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let bin = cell::bin(ctx, home)?;
        for (decl, _) in &self.apis {
            let rd = ctx.register(DriverId(0), bin, Some(&decl.api))?;
            ctx.report(
                rd,
                Flags::READ.union(Flags::CONTAINER),
                core::slice::from_ref(decl),
            )?;
        }
        Ok(())
    }
}

impl Driver for Coreutils {
    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        self.streams.open(rd).map(|()| rd.0).into()
    }

    fn read(
        &self,
        ctx: &dyn Calls,
        h: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        self.streams.bytes(ctx, Rd(h), at, len).into()
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        h: u64,
        api: Hash,
        number: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        let rd = Rd(h);
        if api == command_stream::hash() {
            return command_stream::dispatch(self, ctx, rd, number, input)
                .into();
        }
        let [(_, stat), (_, ls), (_, tree), (_, cat), (_, grep), (_, dir)] =
            &self.apis;
        let result = match api {
            a if a == *stat => stat::dispatch(self, ctx, rd, number, input),
            a if a == *ls => ls::dispatch(self, ctx, rd, number, input),
            a if a == *tree => tree::dispatch(self, ctx, rd, number, input),
            a if a == *cat => cat::dispatch(self, ctx, rd, number, input),
            a if a == *grep => grep::dispatch(self, ctx, rd, number, input),
            a if a == *dir => grep_dir::dispatch(self, ctx, rd, number, input),
            _ => Err(Error::Unsupported),
        };
        result.into()
    }

    fn close(&self, ctx: &dyn Calls, h: u64) -> Reply<()> {
        self.streams.close(ctx, Rd(h)).into()
    }
}
