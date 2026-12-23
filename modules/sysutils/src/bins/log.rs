//! Read structured log entries from a sequence and render their fields.

use alloc::string::String;
use alloc::vec::Vec;

use reovim_kernel_interface::{Calls, Error, Rd};

use crate::Sysutils;

reovim_sdk::declare! {
    use crate::values::Entry;
    api log ver 2 {
        1 value(request: Request) -> [Entry; 4097]: READ;
        2 show(request: Show) -> utf8(65_536): READ;
    }
    record Request { surface: utf8(256), args: Input }
    record Input { since: u64 }
    record Show { surface: utf8(256), presentation: bool, args: Entry }
}

pub(crate) use log::{decl, dispatch};

impl log::Api for Sysutils {
    fn value(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        request: log::Request,
    ) -> Result<Vec<crate::values::Entry>, Error> {
        let (left, entries) = crate::values::read(ctx, request.args.since)?;
        Ok(left
            .into_iter()
            .chain(entries)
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
        crate::values::shown(
            ctx,
            &request.surface,
            request.presentation,
            &request.args,
        )
    }
}
