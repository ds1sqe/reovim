//! `log`, a Driver under `/bin`: its declaration and its run. The
//! slots it is served through are the crate's.
//!
//! One run answers with an output cell holding one line per entry of
//! `/sys/log` from `from` on, `seq time mark level text`, as the Kernel
//! wrote it. `from` 0 is from the first entry the ring still holds.

use alloc::string::String;
use alloc::vec::Vec;

use reovim_kernel_interface::{Calls, Error, Op, Rd};

use crate::Sysutils;
use crate::entries;

reovim_sdk::declare! {
    use crate::values::Entry;
    api log ver 1 {
        0 run(args: Args) -> Rd: READ;
        1 value(request: Request) -> [Entry; 4096]: READ;
        2 show(request: Show) -> utf8(65_536): READ;
    }
    record Request { surface: utf8(256), args: Input }
    record Input { since: u64 }
    record Show { surface: utf8(256), args: Entry }
    record Args { from: u64 }
}

/// What a run takes, beside the api it belongs to.
pub use log::Args;
pub(crate) use log::{decl, dispatch};

impl log::Api for Sysutils {
    fn value(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        request: log::Request,
    ) -> Result<Vec<crate::values::Entry>, Error> {
        Ok(crate::values::read(ctx, request.args.since)?
            .into_iter()
            .map(|entry| {
                crate::values::entry(
                    entry,
                    crate::values::View {
                        log: true,
                        t: false,
                        T: false,
                        H: false,
                        d: false,
                        r: false,
                        x: false,
                        boot: 0,
                        previous: false,
                        last: 0,
                    },
                )
            })
            .collect())
    }

    fn show(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        request: log::Show,
    ) -> Result<String, Error> {
        crate::values::shown(ctx, &request.surface, &request.args)
    }

    fn run(&self, ctx: &dyn Calls, rd: Rd, args: Args) -> Result<Rd, Error> {
        let h = entries::open(ctx)?;
        let read = entries::from(ctx, h, args.from);
        let _ = ctx.submit(Op::Close { h });
        let mut text = String::new();
        for entry in read? {
            text.push_str(&entry.line());
        }
        self.cell(ctx, rd, text.into_bytes())
    }
}
